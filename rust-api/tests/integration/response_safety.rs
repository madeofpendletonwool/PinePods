//! Feed-supplied URLs stay on the public internet, and what the API serves can't run script.

use crate::harness::*;

const INTERNAL_URL: &str = "http://10.255.255.1/secret.mp3";

async fn subscribed_to_internal_enclosure(app: &TestApp, user: &TestUser) -> (i32, i32) {
    let feed = Feed::new("Internal Show").episode(Episode::new(1).enclosure(INTERNAL_URL));
    let url = app.feed("internal.xml", &feed);
    let podcast = app.subscribe(user, &url, 1).await;
    let episode = app.episodes(user, podcast).await[0]["Episodeid"].as_i64().unwrap() as i32;
    (podcast, episode)
}

#[tokio::test]
async fn client_download_refuses_an_internal_enclosure() {
    let app = TestApp::new().await;
    let alice = app.user("alice").await;
    let (_, episode) = subscribed_to_internal_enclosure(&app, &alice).await;

    app.get(&format!("/api/episodes/{episode}/download")).key(&alice).send().await.assert_status(400);
}

#[tokio::test]
async fn server_download_of_an_internal_enclosure_never_completes() {
    let app = TestApp::new().await;
    let alice = app.user("alice").await;
    let (_, episode) = subscribed_to_internal_enclosure(&app, &alice).await;

    app.post("/api/data/download_podcast")
        .key(&alice)
        .json(&json!({ "episode_id": episode, "user_id": alice.id, "is_youtube": false }))
        .send()
        .await
        .assert_ok();

    let failed = eventually("the download task to fail", || async {
        let tasks = app.get(&format!("/api/tasks/user/{}", alice.id)).key(&alice).send().await.ok_json();
        let failed = tasks.to_string().to_lowercase().contains("refusing to download");
        failed.then_some(true)
    })
    .await;
    assert!(failed);

    let list = app.get("/api/data/download_episode_list").key(&alice).query("user_id", alice.id).send().await.ok_json();
    assert!(!list.to_string().contains("Internal Show"), "{list}");
}

#[tokio::test]
async fn image_proxy_refuses_internal_hosts() {
    let app = TestApp::new().await;
    for url in ["http://10.0.0.1/a.png", "http://169.254.169.254/a.png", "http://100.64.0.1/a.png"] {
        app.get("/api/proxy/image").query("url", url).send().await.assert_status(403);
    }
}

#[tokio::test]
async fn api_responses_cannot_run_script_when_opened_directly() {
    let app = TestApp::new().await;

    let api = app.get("/api/proxy/image").query("url", "http://10.0.0.1/a.svg").send().await;
    let csp = api.headers["content-security-policy"].to_str().unwrap();
    assert!(csp.contains("sandbox") && csp.contains("script-src 'none'"), "{csp}");
    assert_eq!(api.headers["x-content-type-options"], "nosniff");

    let docs = app.get("/api/docs").send().await;
    assert!(!docs.headers.contains_key("content-security-policy"), "the docs page needs its scripts");
}

#[tokio::test]
async fn another_users_podcast_cannot_be_acted_on_by_id() {
    let app = TestApp::new().await;
    let (alice, bob) = (app.user("alice").await, app.user("bob").await);
    let url = app.feed("private.xml", &Feed::with_episodes("Private Show", 1));
    let podcast = app.subscribe(&alice, &url, 1).await;

    app.post("/api/data/download_all_podcast")
        .key(&bob)
        .json(&json!({ "podcast_id": podcast, "user_id": bob.id, "is_youtube": false }))
        .send()
        .await
        .assert_status(404);

    let boundary = "pinepodsboundary";
    let field = |name: &str, value: &str| {
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
    };
    let body = format!(
        "{}{}--{boundary}\r\nContent-Disposition: form-data; name=\"artwork\"; filename=\"x.html\"\r\n\r\nGIF89a<script></script>\r\n--{boundary}--\r\n",
        field("podcast_id", &podcast.to_string()),
        field("user_id", &bob.id.to_string()),
    );
    app.post("/api/data/add_local_podcast_artwork")
        .key(&bob)
        .raw_body(body.into_bytes(), "multipart/form-data; boundary=pinepodsboundary")
        .send()
        .await
        .assert_status(404);
}
