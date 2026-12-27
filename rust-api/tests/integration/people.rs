//! People: credits stored at refresh, one identity across shows, follows, PodPeopleDB sync and
//! contributions, and episodes from shows outside the library.

use crate::harness::*;
use pinepods_api::services::people::{external, podpeople, Endpoints};

fn person_tag(role: &str, name: &str) -> String {
    format!("    <podcast:person role=\"{role}\">{name}</podcast:person>\n")
}

fn endpoints(app: &TestApp) -> Endpoints {
    Endpoints::from_config(&app.state.config)
}

async fn podcast_people(app: &TestApp, u: &TestUser, podcast_id: i32) -> Value {
    app.get(&format!("/api/data/people/podcast/{podcast_id}")).key(u).send().await.ok_json()
}

async fn episode_people(app: &TestApp, u: &TestUser, episode_id: i32) -> Value {
    app.get(&format!("/api/data/people/episode/{episode_id}")).key(u).send().await.ok_json()
}

fn names(list: &Value) -> Vec<String> {
    let mut v: Vec<String> = list.as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap().to_string()).collect();
    v.sort();
    v
}

fn find<'a>(list: &'a Value, name: &str) -> &'a Value {
    list.as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == name)
        .unwrap_or_else(|| panic!("{name} not in {list:#}"))
}

/// A show with a channel host, a recurring guest, and an episode-level co-host.
fn show(title: &str) -> Feed {
    Feed::new(title)
        .extra(&person_tag("host", "Alice Host"))
        .episode(Episode::new(1).extra(&person_tag("guest", "Bob Guest")))
        .episode(Episode::new(2).extra(&format!("{}{}", person_tag("guest", "Bob Guest"), person_tag("co-host", "Carol Cohost"))))
        .episode(Episode::new(3))
}

#[tokio::test(flavor = "multi_thread")]
async fn credits_are_stored_at_refresh_and_pages_never_fetch_the_feed() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let feed_url = app.fixtures().serve_feed("show.xml", show("Stored Show").to_xml());
    let pod = app.subscribe(&user, &feed_url, 3).await;
    let fetches = app.fixtures().hits("show.xml").len();

    let credits = podcast_people(&app, &user, pod).await;
    assert_eq!(names(&credits["people"]), ["Alice Host"], "{credits:#}");
    let alice = find(&credits["people"], "Alice Host");
    assert_eq!(alice["scope"], "podcast");
    assert_eq!(alice["sources"], json!(["feed"]));
    assert_eq!(alice["verified"], true);
    assert_eq!(names(&credits["guests"]), ["Bob Guest", "Carol Cohost"]);
    assert_eq!(find(&credits["guests"], "Bob Guest")["episode_count"], 2);

    // The legacy podcast endpoint reads the same stored data.
    let legacy = app
        .get("/api/data/fetch_podcasting_2_pod_data")
        .key(&user)
        .query("podcast_id", pod)
        .query("user_id", user.id)
        .send()
        .await
        .ok_json();
    assert_eq!(names(&legacy["people"]), ["Alice Host"]);

    // Episode 2 names its own co-host, so the show's host isn't added; episode 3 has no tags
    // and gets the show's regulars.
    let two = app.episode_id(&user, pod, "Episode 2").await;
    let three = app.episode_id(&user, pod, "Episode 3").await;
    let ep2 = episode_people(&app, &user, two).await;
    assert_eq!(names(&ep2), ["Bob Guest", "Carol Cohost"], "{ep2:#}");
    assert_eq!(find(&ep2, "Bob Guest")["scope"], "episode");
    assert_eq!(names(&episode_people(&app, &user, three).await), ["Alice Host"]);

    assert_eq!(app.fixtures().hits("show.xml").len(), fetches, "page loads must not fetch the feed");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_feed_without_people_has_no_placeholder_host() {
    let app = TestApp::new().await;
    let user = app.user("plain").await;
    let feed_url = app.fixtures().serve_feed("plain.xml", Feed::with_episodes("No Tags", 2).to_xml());
    let pod = app.subscribe(&user, &feed_url, 2).await;
    let credits = podcast_people(&app, &user, pod).await;
    assert_eq!(credits["people"], json!([]), "{credits:#}");
    assert_eq!(credits["guests"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn changed_feed_tags_replace_stored_credits() {
    let app = TestApp::new().await;
    let user = app.user("refresher").await;
    let feed_url = app.fixtures().serve_feed("changing.xml", show("Changing").to_xml());
    let pod = app.subscribe(&user, &feed_url, 3).await;

    let updated = Feed::new("Changing")
        .extra(&person_tag("host", "New Host"))
        .episode(Episode::new(1))
        .episode(Episode::new(2))
        .episode(Episode::new(3));
    app.fixtures().serve_feed("changing.xml", updated.to_xml());
    app.refresh().await;
    let credits = eventually("new host stored", || async {
        let c = podcast_people(&app, &user, pod).await;
        (names(&c["people"]) == ["New Host"]).then_some(c)
    })
    .await;
    assert_eq!(credits["guests"], json!([]), "{credits:#}");
}

#[tokio::test(flavor = "multi_thread")]
async fn one_person_across_shows_and_follows_follow_them_everywhere() {
    let app = TestApp::new().await;
    let user = app.user("fan").await;
    let a = app.fixtures().serve_feed(
        "a.xml",
        Feed::new("Show A").extra(&person_tag("host", "Dana Smith")).episode(Episode::new(1)).episode(Episode::new(2)).to_xml(),
    );
    // Same person, written differently.
    let b = app.fixtures().serve_feed(
        "b.xml",
        Feed::new("Show B").extra(&person_tag("host", "dana  SMITH")).episode(Episode::new(11)).to_xml(),
    );
    let pod_a = app.subscribe(&user, &a, 2).await;
    let pod_b = app.subscribe(&user, &b, 1).await;
    let id_a = podcast_people(&app, &user, pod_a).await["people"][0]["id"].as_i64().unwrap();
    let id_b = podcast_people(&app, &user, pod_b).await["people"][0]["id"].as_i64().unwrap();
    assert_eq!(id_a, id_b, "one person, not one per show");

    app.post(&format!("/api/data/people/{id_a}/follow")).key(&user).send().await.assert_ok();
    let followed = app.get("/api/data/people/followed").key(&user).send().await.ok_json();
    assert_eq!(names(&followed), ["Dana Smith"]);
    assert_eq!(podcast_people(&app, &user, pod_b).await["people"][0]["followed"], true);

    let profile = app.get(&format!("/api/data/people/{id_a}")).key(&user).send().await.ok_json();
    assert_eq!(profile["person"]["followed"], true);
    let mut shows: Vec<&str> = profile["podcasts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| !p["podcastid"].is_null())
        .map(|p| p["podcastname"].as_str().unwrap())
        .collect();
    shows.sort();
    assert_eq!(shows, ["Show A", "Show B"], "{profile:#}");
    assert_eq!(profile["episodes"].as_array().unwrap().len(), 3, "every episode of shows they host");

    app.delete(&format!("/api/data/people/{id_a}/follow")).key(&user).send().await.assert_ok();
    assert_eq!(app.get("/api/data/people/followed").key(&user).send().await.ok_json(), json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn people_endpoints_only_show_your_own_library() {
    let app = TestApp::new().await;
    let owner = app.user("owner").await;
    let other = app.user("other").await;
    let feed_url = app.fixtures().serve_feed("mine.xml", show("Mine").to_xml());
    let pod = app.subscribe(&owner, &feed_url, 3).await;
    let ep = app.episode_id(&owner, pod, "Episode 1").await;

    app.get(&format!("/api/data/people/podcast/{pod}")).key(&other).send().await.assert_status(404);
    app.get(&format!("/api/data/people/episode/{ep}")).key(&other).send().await.assert_status(404);
    app.get("/api/data/fetch_podcasting_2_pod_data")
        .key(&other)
        .query("podcast_id", pod)
        .query("user_id", owner.id)
        .send()
        .await
        .assert_status(403);
    app.post("/api/data/people/contribute")
        .key(&other)
        .json(&json!({ "podcast_id": pod, "people": [{ "name": "Sneaky" }] }))
        .send()
        .await
        .assert_status(404);

    // A person's page lists only the viewer's own shows.
    let id = podcast_people(&app, &owner, pod).await["people"][0]["id"].as_i64().unwrap();
    let profile = app.get(&format!("/api/data/people/{id}")).key(&other).send().await.ok_json();
    assert_eq!(profile["episodes"], json!([]), "{profile:#}");
    assert!(profile["podcasts"].as_array().unwrap().iter().all(|p| p["podcastid"].is_null()));
}

fn community_batch() -> Value {
    json!({ "results": [{
        "index": 0,
        "podcast_id": 5,
        "podcastindex_id": null,
        "feed_url": null,
        "people": [
            { "person": { "id": 77, "slug": "eve", "name": "Eve Community", "img": null, "verified": false },
              "roles": ["host"], "group": "", "scope": "podcast", "episode_count": 0,
              "sources": ["community"], "verified": false },
            // Feed credits come from our own copy of the feed, so this one is ignored.
            { "person": { "id": 78, "slug": "alice", "name": "Alice Host", "img": null, "verified": true },
              "roles": ["host"], "group": "", "scope": "podcast", "episode_count": 0,
              "sources": ["feed"], "verified": true }
        ],
        "episode_credits": [
            { "person": { "id": 79, "slug": "frank", "name": "Frank Guest", "img": null, "verified": false },
              "role": "guest", "group": "", "episode_guid": "guid-1", "enclosure_url": null,
              "episode_title": "Episode 1", "verified": false }
        ]
    }]})
}

#[tokio::test(flavor = "multi_thread")]
async fn podpeople_sync_adds_and_removes_community_credits() {
    let app = TestApp::new().await;
    let user = app.user("synced").await;
    let feed_url = app.fixtures().serve_feed("community.xml", show("Community").to_xml());
    let pod = app.subscribe(&user, &feed_url, 3).await;
    let batch = "people-api/api/v2/podcasts/batch";
    app.fixtures().serve(batch, Fixture::new("application/json", community_batch().to_string()));

    podpeople::sync(app.db(), &endpoints(&app), None).await.unwrap();
    let credits = podcast_people(&app, &user, pod).await;
    assert_eq!(names(&credits["people"]), ["Alice Host", "Eve Community"], "{credits:#}");
    let eve = find(&credits["people"], "Eve Community");
    assert_eq!(eve["sources"], json!(["podpeople"]));
    assert_eq!(eve["verified"], false);
    assert_eq!(eve["podpeople_id"], 77);
    assert_eq!(find(&credits["people"], "Alice Host")["sources"], json!(["feed"]));
    let one = app.episode_id(&user, pod, "Episode 1").await;
    assert!(names(&episode_people(&app, &user, one).await).contains(&"Frank Guest".to_string()));

    // PodPeopleDB unreachable: keep what we have.
    app.fixtures().serve(batch, Fixture::new("text/plain", "down").status(503));
    podpeople::sync(app.db(), &endpoints(&app), None).await.unwrap();
    assert_eq!(names(&podcast_people(&app, &user, pod).await["people"]), ["Alice Host", "Eve Community"]);

    // Removed upstream: removed here.
    app.fixtures().serve(batch, Fixture::new("application/json", json!({ "results": [] }).to_string()));
    podpeople::sync(app.db(), &endpoints(&app), None).await.unwrap();
    assert_eq!(names(&podcast_people(&app, &user, pod).await["people"]), ["Alice Host"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn contributions_go_to_podpeople_and_show_up_right_away() {
    let app = TestApp::new().await;
    let user = app.user("helper").await;
    let feed_url = app.fixtures().serve_feed("helped.xml", Feed::with_episodes("Needs Hosts", 2).to_xml());
    let pod = app.subscribe(&user, &feed_url, 2).await;
    let submissions = "people-api/api/v2/submissions";
    app.fixtures().serve(
        submissions,
        Fixture::new(
            "application/json",
            json!({
                "submission_id": 1, "podcast": null, "episode_id": null,
                "credits": [{ "credit_id": 1, "role": "host", "created": true, "new_person": true,
                              "person": { "id": 90, "slug": "gina-new", "name": "Gina New", "img": null, "verified": false } }]
            })
            .to_string(),
        ),
    );

    let after = app
        .post("/api/data/people/contribute")
        .key(&user)
        .json(&json!({ "podcast_id": pod, "people": [{ "name": "Gina New" }] }))
        .send()
        .await
        .ok_json();
    assert_eq!(names(&after), ["Gina New"], "{after:#}");
    assert_eq!(find(&after, "Gina New")["verified"], false);
    assert_eq!(names(&podcast_people(&app, &user, pod).await["people"]), ["Gina New"]);

    let hits = app.fixtures().hits(submissions);
    assert_eq!(hits.len(), 1);
    assert!(hits[0].headers.get("x-podpeople-client").is_some_and(|v| v.starts_with("pinepods/")), "{:?}", hits[0].headers);

    // PodPeopleDB's refusal is passed on.
    app.fixtures().serve(submissions, Fixture::new("application/json", r#"{"error":"add at least one person"}"#).status(400));
    let resp = app
        .post("/api/data/people/contribute")
        .key(&user)
        .json(&json!({ "podcast_id": pod, "people": [{ "name": "Someone" }] }))
        .send()
        .await;
    resp.assert_status(400);
    assert!(resp.text().contains("add at least one person"), "{}", resp.text());
}

#[tokio::test(flavor = "multi_thread")]
async fn external_episodes_come_from_shows_outside_the_library() {
    let app = TestApp::new().await;
    let user = app.user("explorer").await;
    let feed_url = app.fixtures().serve_feed("home.xml", show("Home Show").to_xml());
    let pod = app.subscribe(&user, &feed_url, 3).await;
    let id = podcast_people(&app, &user, pod).await["people"][0]["id"].as_i64().unwrap() as i32;

    let item = |title: &str, feed: &str, t: i64| {
        json!({ "title": title, "enclosureUrl": format!("https://cdn.example.invalid/{title}.mp3"),
                "datePublished": t, "duration": 600, "feedTitle": format!("Feed of {title}"),
                "feedUrl": feed, "feedId": 42, "guid": title, "description": "d", "image": "", "feedImage": "https://img.example.invalid/f.jpg" })
    };
    app.fixtures().serve(
        "search-api/api/search",
        Fixture::new(
            "application/json",
            json!({ "items": [
                item("Elsewhere", "https://other.example.invalid/feed.xml", 1_700_000_000),
                // A show the user already has: shown with their library, not as external.
                item("AtHome", &feed_url, 1_700_000_100),
            ]})
            .to_string(),
        ),
    );
    external::refresh(app.db(), &endpoints(&app), id).await.unwrap();

    let profile = app.get(&format!("/api/data/people/{id}")).key(&user).send().await.ok_json();
    let titles: Vec<&str> = profile["external_episodes"].as_array().unwrap().iter().map(|e| e["episodetitle"].as_str().unwrap()).collect();
    assert_eq!(titles, ["Elsewhere"], "{profile:#}");
    assert_eq!(profile["external_episodes"][0]["episodeid"], -1);
    assert_eq!(profile["refreshing"], false, "fresh list, no background refresh");
    let elsewhere = profile["podcasts"].as_array().unwrap().iter().find(|p| p["podcastid"].is_null()).unwrap();
    assert_eq!(elsewhere["feedurl"], "https://other.example.invalid/feed.xml");
    assert_eq!(elsewhere["artworkurl"], "https://img.example.invalid/f.jpg");
}

fn batch_keys(app: &TestApp) -> Vec<Value> {
    app.fixtures()
        .hits("people-api/api/v2/podcasts/batch")
        .iter()
        .flat_map(|h| serde_json::from_slice::<Value>(&h.body).unwrap()["podcasts"].as_array().unwrap().clone())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn private_feed_addresses_never_reach_podpeople() {
    let app = TestApp::new().await;
    let user = app.user("patron").await;
    let public_url = app.fixtures().serve_feed("public.xml", show("Public").to_xml());
    let private_url = format!("{}?auth=s3cr3t-token", app.fixtures().serve_feed("members.xml", show("Members").to_xml()));
    app.subscribe(&user, &public_url, 3).await;
    let private = app.subscribe(&user, &private_url, 3).await;
    app.fixtures().serve("people-api/api/v2/podcasts/batch", Fixture::new("application/json", json!({ "results": [] }).to_string()));

    podpeople::sync(app.db(), &endpoints(&app), None).await.unwrap();
    let keys = batch_keys(&app);
    assert!(keys.iter().any(|k| k["feed_url"] == public_url.as_str()), "{keys:#?}");
    let sent = serde_json::to_string(&keys).unwrap();
    assert!(!sent.contains("s3cr3t"), "{sent}");

    // Added people stay on this server.
    let target = app.get(&format!("/api/data/people/podcast/{private}/contribution_target")).key(&user).send().await.ok_json();
    assert_eq!(target["shared"], false);
    let after = app
        .post("/api/data/people/contribute")
        .key(&user)
        .json(&json!({ "podcast_id": private, "people": [{ "name": "Pat Premium" }] }))
        .send()
        .await
        .ok_json();
    assert!(app.fixtures().hits("people-api/api/v2/submissions").is_empty());
    let pat = find(&after, "Pat Premium");
    assert_eq!(pat["sources"], json!(["local"]));
    assert_eq!(pat["verified"], true);

    // Neither the sync nor a refresh removes them; removing does.
    podpeople::sync(app.db(), &endpoints(&app), None).await.unwrap();
    let people = podcast_people(&app, &user, private).await;
    assert!(names(&people["people"]).contains(&"Pat Premium".to_string()), "{people:#}");
    let id = pat["id"].as_i64().unwrap();
    let after = app
        .post("/api/data/people/remove_local")
        .key(&user)
        .json(&json!({ "podcast_id": private, "person_id": id }))
        .send()
        .await
        .ok_json();
    assert!(!names(&after).contains(&"Pat Premium".to_string()), "{after:#}");
}

#[tokio::test(flavor = "multi_thread")]
async fn people_turned_off_never_calls_podpeople() {
    let app = TestApp::with_config(|c| c.api.people_enabled = false).await;
    let user = app.user("offline").await;
    let feed_url = app.fixtures().serve_feed("quiet.xml", show("Quiet").to_xml());
    let pod = app.subscribe(&user, &feed_url, 3).await;

    let api = endpoints(&app);
    assert!(!podpeople::sync_enabled(&api));
    let config = app.get("/api/data/config").key(&user).send().await.ok_json();
    assert_eq!(config["people_enabled"], false);
    assert_eq!(config["search_enabled"], true);

    let target = app.get(&format!("/api/data/people/podcast/{pod}/contribution_target")).key(&user).send().await.ok_json();
    assert_eq!(target["shared"], false);
    let after = app
        .post("/api/data/people/contribute")
        .key(&user)
        .json(&json!({ "podcast_id": pod, "people": [{ "name": "Local Lou" }] }))
        .send()
        .await
        .ok_json();
    assert_eq!(find(&after, "Local Lou")["sources"], json!(["local"]));
    let hits = app.get("/api/data/people/search?q=Lou").key(&user).send().await.ok_json();
    assert_eq!(names(&hits), ["Local Lou"]);
    let discover = app.get("/api/data/podpeople/discover?kind=top-hosts").key(&user).send().await.ok_json();
    assert_eq!(discover, json!([]));
    assert!(app.fixtures().hits("people-api/api/v2/submissions").is_empty());
    assert!(app.fixtures().hits("people-api/api/v2/people/search").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn search_turned_off_never_calls_the_search_service() {
    let app = TestApp::with_config(|c| c.api.search_enabled = false).await;
    let user = app.user("nosearch").await;
    app.fixtures().serve("search-api/api/search", Fixture::new("application/json", json!({ "feeds": [] }).to_string()));

    let config = app.get("/api/data/config").key(&user).send().await.ok_json();
    assert_eq!(config["search_enabled"], false);
    app.get("/api/data/proxy_search?query=news&index=podcastindex").key(&user).send().await.assert_status(503);
    app.get("/api/data/proxy_trending").key(&user).send().await.assert_status(503);
    app.get("/api/data/proxy_categories").key(&user).send().await.assert_status(503);
    assert!(app.fixtures().hits("search-api/api/search").is_empty());

    // Adding by feed URL still works.
    let feed_url = app.fixtures().serve_feed("direct.xml", show("Direct").to_xml());
    app.subscribe(&user, &feed_url, 3).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_page_has_what_podpeople_says_about_them() {
    let app = TestApp::new().await;
    let user = app.user("curious").await;
    let feed_url = app.fixtures().serve_feed("known.xml", show("Known Show").to_xml());
    let pod = app.subscribe(&user, &feed_url, 3).await;
    let id = podcast_people(&app, &user, pod).await["people"][0]["id"].as_i64().unwrap() as i32;
    exec(&app, &format!(r#"UPDATE "Persons" SET podpeopleid = 77, href = NULL WHERE personid = {id}"#)).await;
    let answer = |bio: Value, website: &str| {
        let person = json!({ "id": 77, "name": "Someone", "bio": bio, "website": website });
        Fixture::new("application/json", json!({ "person": person, "podcasts": [], "recent_episodes": [] }).to_string())
    };
    let route = "people-api/api/v2/people/77";
    let person = || async { app.get(&format!("/api/data/people/{id}")).key(&user).send().await.ok_json()["person"].clone() };

    // Only web addresses are kept.
    app.fixtures().serve(route, answer(json!(" Hosts <b>shows</b>. "), "javascript:alert(1)"));
    external::refresh(app.db(), &endpoints(&app), id).await.unwrap();
    let shown = person().await;
    assert_eq!(shown["bio"], "Hosts <b>shows</b>.", "as it is: apps show it as text");
    assert!(shown["href"].is_null(), "{shown:#}");

    app.fixtures().serve(route, answer(json!("Hosts shows."), "https://someone.example/"));
    external::refresh(app.db(), &endpoints(&app), id).await.unwrap();
    assert_eq!(person().await["href"], "https://someone.example/");

    // Out of reach: kept. Taken down there: gone here.
    app.fixtures().serve(route, Fixture::new("text/plain", "down").status(500));
    external::refresh(app.db(), &endpoints(&app), id).await.unwrap();
    assert_eq!(person().await["bio"], "Hosts shows.");
    app.fixtures().serve(route, answer(Value::Null, ""));
    external::refresh(app.db(), &endpoints(&app), id).await.unwrap();
    assert!(person().await["bio"].is_null());
}
