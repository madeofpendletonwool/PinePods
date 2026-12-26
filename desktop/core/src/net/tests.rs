use std::sync::Arc;

use serde_json::json;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::*;

const KEY: &str = "3f2b";

fn connection() -> Arc<Connection> {
    Arc::new(Connection::new())
}

fn client(connection: &Arc<Connection>) -> Client {
    Client::build(reqwest::Client::builder(), connection.clone()).unwrap()
}

fn cf(value: &str) -> Vec<CustomHeader> {
    vec![CustomHeader {
        name: "CF-Access-Client-Secret".into(),
        value: value.into(),
    }]
}

fn episode() -> serde_json::Value {
    json!({
        "podcastname": "Show",
        "episodetitle": "One",
        "episodeurl": "https://pods.test/1.mp3",
        "episodepubdate": "2026-01-01",
    })
}

fn proof() -> ServerProof {
    ServerProof {
        key: KEY.into(),
        digests: ServerProof::digests_of(KEY, &episode()),
        expires: i64::MAX,
    }
}

/// A PinePods server that knows the share link, or doesn't.
async fn pinepods(knows_link: bool) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(path("/api/pinepods_check"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"pinepods_instance": true})))
        .mount(&server)
        .await;
    let link = if knows_link {
        ResponseTemplate::new(200).set_body_json(json!({ "episode": episode() }))
    } else {
        ResponseTemplate::new(404)
    };
    Mock::given(path(format!("/api/data/episode_by_url/{KEY}")))
        .respond_with(link)
        .mount(&server)
        .await;
    Mock::given(path("/api/data/ping"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    server
}

async fn seen(server: &MockServer, at: &str) -> Vec<Request> {
    let all = server.received_requests().await.unwrap_or_default();
    all.into_iter().filter(|r| r.url.path() == at).collect()
}

#[tokio::test]
async fn custom_headers_only_go_to_the_server() {
    let (server, other) = (MockServer::start().await, MockServer::start().await);
    for s in [&server, &other] {
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200))
            .mount(s)
            .await;
    }
    let conn = connection();
    conn.open(&server.uri(), false);
    conn.set_headers(cf("secret"));
    let http = client(&conn);
    http.get(format!("{}/x", server.uri()))
        .send()
        .await
        .unwrap();
    http.get(format!("{}/x", other.uri())).send().await.unwrap();
    assert!(
        seen(&server, "/x").await[0]
            .headers
            .contains_key("cf-access-client-secret")
    );
    assert!(
        !seen(&other, "/x").await[0]
            .headers
            .contains_key("cf-access-client-secret")
    );
}

#[tokio::test]
async fn a_redirect_elsewhere_takes_no_credentials() {
    let (server, other) = (MockServer::start().await, MockServer::start().await);
    Mock::given(path("/here"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", "/there"))
        .mount(&server)
        .await;
    Mock::given(path("/there"))
        .and(header("api-key", "k"))
        .respond_with(
            ResponseTemplate::new(307)
                .insert_header("location", format!("{}/away", other.uri()).as_str()),
        )
        .mount(&server)
        .await;
    Mock::given(path("/away"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&other)
        .await;
    let conn = connection();
    conn.open(&server.uri(), false);
    conn.set_headers(cf("secret"));
    let answer = client(&conn)
        .get(format!("{}/here", server.uri()))
        .header("Api-Key", "k")
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), 200);
    let away = &seen(&other, "/away").await[0].headers;
    assert!(!away.contains_key("api-key"));
    assert!(!away.contains_key("cf-access-client-secret"));
}

#[tokio::test]
async fn the_second_address_takes_over_when_the_first_is_gone() {
    let second = pinepods(true).await;
    let conn = connection();
    // Nothing listens there.
    conn.open("http://127.0.0.1:9", false);
    conn.set_proof(Some(proof()));
    assert_eq!(conn.set_alternate(&second.uri()).await, AddressCheck::Ok);
    let answer = client(&conn)
        .get("http://127.0.0.1:9/api/data/ping?a=1")
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), 200);
    assert_eq!(
        seen(&second, "/api/data/ping").await[0].url.query(),
        Some("a=1")
    );
    assert_eq!(conn.info().active, Some(second.uri()));
}

#[tokio::test]
async fn a_stranger_at_the_local_address_gets_nothing() {
    let (home, stranger) = (pinepods(true).await, pinepods(false).await);
    let conn = connection();
    conn.open(&home.uri(), false);
    conn.set_headers(cf("secret"));
    conn.set_proof(Some(proof()));
    assert_eq!(
        conn.set_alternate(&stranger.uri()).await,
        AddressCheck::DifferentServer
    );
    assert_eq!(conn.info().alternate, None);
    for request in stranger.received_requests().await.unwrap() {
        assert!(!request.headers.contains_key("cf-access-client-secret"));
        assert!(!request.headers.contains_key("api-key"));
    }
}

#[tokio::test]
async fn plain_http_is_checked_again_on_another_network() {
    let (home, other) = (pinepods(true).await, pinepods(true).await);
    let conn = connection();
    conn.open(&home.uri(), false);
    conn.set_proof(Some(proof()));
    conn.set_alternate(&other.uri()).await;
    assert_eq!(conn.info().active, Some(home.uri()));
    // Somebody else's server has the home address on this network.
    home.reset().await;
    Mock::given(path("/api/pinepods_check"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"pinepods_instance": true})))
        .mount(&home)
        .await;
    conn.pretend_network_changed();
    client(&conn)
        .get(format!("{}/api/data/ping", home.uri()))
        .header("Api-Key", "k")
        .send()
        .await
        .unwrap();
    assert!(seen(&home, "/api/data/ping").await.is_empty());
    assert_eq!(seen(&other, "/api/data/ping").await.len(), 1);
}

#[tokio::test]
async fn sockets_use_the_address_in_use() {
    let second = pinepods(true).await;
    let conn = connection();
    conn.open("http://127.0.0.1:9", false);
    conn.set_headers(cf("secret"));
    conn.set_proof(Some(proof()));
    conn.set_alternate(&second.uri()).await;
    let (url, headers) = conn
        .socket_route("ws://127.0.0.1:9/ws/api/data?x=1")
        .await
        .unwrap();
    assert_eq!(
        url,
        format!("{}/ws/api/data?x=1", second.uri().replace("http", "ws"))
    );
    assert!(headers.contains_key("cf-access-client-secret"));
}

#[test]
fn header_names_and_values_are_checked() {
    assert_eq!(check_name("CF-Access-Client-Id"), Ok(()));
    assert_eq!(check_name("Api-Key"), Err(HeaderProblem::ReservedName));
    assert_eq!(
        check_name("Sec-Fetch-Mode"),
        Err(HeaderProblem::ReservedName)
    );
    assert_eq!(check_name("a b"), Err(HeaderProblem::InvalidName));
    assert_eq!(
        check_value("a\r\nHost: x"),
        Err(HeaderProblem::InvalidValue)
    );
    assert_eq!(check_value(" "), Err(HeaderProblem::EmptyValue));
}

#[test]
fn links_for_others_avoid_the_home_network() {
    let conn = connection();
    conn.open("http://192.168.1.4:8040", false);
    let server = "http://192.168.1.4:8040";
    assert_eq!(conn.public_address(server), server);
}

#[test]
fn values_stay_out_of_debug_output() {
    assert!(!format!("{:?}", cf("secret")).contains("secret\""));
    assert_eq!(
        format!("{:?}", cf("hunter2")),
        "[CustomHeader(CF-Access-Client-Secret)]"
    );
}

mod presence {
    use std::sync::Arc;
    use std::time::Duration;

    use wiremock::matchers::path_regex;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::super::presence::Start;
    use super::super::{Connection, Presence};
    use super::client;
    use crate::api::{HttpApi, PinepodsApi};
    use crate::outbox::{ApiSink, Outbox};

    async fn answer(server: &MockServer, status: u16) {
        server.reset().await;
        Mock::given(path_regex("theme"))
            .respond_with(
                ResponseTemplate::new(status).set_body_json(serde_json::json!({"theme": "Nordic"})),
            )
            .mount(server)
            .await;
    }

    async fn until(presence: &Presence, away: bool) {
        let mut state = presence.subscribe();
        let wait = state.wait_for(|now| *now == away);
        let seen = tokio::time::timeout(Duration::from_secs(5), wait).await;
        assert!(seen.is_ok(), "never {}", if away { "away" } else { "back" });
    }

    async fn watch(server: &str) -> (HttpApi, Presence) {
        let connection = Arc::new(Connection::new());
        connection.open(server, false);
        let api = HttpApi::new(client(&connection), server, "k".into(), 1);
        let sink = ApiSink::new(Arc::new(api.clone()));
        let outbox = Outbox::open(Arc::new(sink), None);
        let presence = Presence::new(api.clone(), outbox, Start::Reached);
        tokio::spawn(presence.clone().watch(connection));
        tokio::time::sleep(Duration::from_millis(50)).await;
        (api, presence)
    }

    #[tokio::test]
    async fn a_server_going_away_and_coming_back_is_noticed() {
        // Answers for the server, as a proxy does while it's down.
        let server = MockServer::start().await;
        answer(&server, 200).await;
        let (api, presence) = watch(&server.uri()).await;
        assert!(api.get_theme().await.is_ok());
        assert!(!presence.is_away());

        answer(&server, 502).await;
        assert!(api.get_theme().await.is_err());
        until(&presence, true).await;
        answer(&server, 200).await;
        until(&presence, false).await;
    }

    #[tokio::test]
    async fn no_network_is_noticed() {
        let (api, presence) = watch("http://127.0.0.1:1").await;
        assert!(api.get_queue().await.is_err());
        until(&presence, true).await;
    }

    #[tokio::test]
    async fn one_failing_request_is_not_an_absent_server() {
        let server = MockServer::start().await;
        answer(&server, 200).await;
        Mock::given(path_regex("queue"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        let (api, presence) = watch(&server.uri()).await;
        for _ in 0..3 {
            assert!(api.get_queue().await.is_err());
            tokio::time::sleep(Duration::from_millis(60)).await;
            assert!(!presence.is_away());
        }
    }
}
