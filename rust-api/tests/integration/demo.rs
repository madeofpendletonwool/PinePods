//! Public demo mode: throwaway accounts that expire, and nothing that writes files or manages
//! the server.

use crate::harness::sql::{exec, int};
use crate::harness::*;

const SEED: &str = "demo/starter.xml";

pub(crate) async fn demo_app(tweak: impl FnOnce(&mut pinepods_api::config::DemoConfig)) -> TestApp {
    let app = TestApp::with_config_and_fixtures(|config, fixtures| {
        config.demo.enabled = true;
        config.demo.seed_feeds = vec![fixtures.url(SEED)];
        tweak(&mut config.demo);
    })
    .await;
    let feed = Feed::new(&format!("Demo Starter {}", app.tag)).episode(Episode::new(1)).episode(Episode::new(2));
    app.feed(SEED, &feed);
    app
}

/// Start a demo the way the login page does; returns the visitor as a test user.
pub(crate) async fn start(app: &TestApp, client: &str) -> TestUser {
    let resp = app.post("/api/data/demo_session").header("x-forwarded-for", client).send().await;
    let body = resp.ok_json();
    TestUser {
        id: body["user_id"].as_i64().expect("user_id") as i32,
        username: body["username"].as_str().expect("username").to_string(),
        password: String::new(),
        email: String::new(),
        api_key: body["api_key"].as_str().expect("api_key").to_string(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_normal_server_is_not_a_demo() {
    let app = TestApp::new().await;
    let status = app.get("/api/data/demo_status").send().await.ok_json();
    assert_eq!(status["enabled"], json!(false));
    app.post("/api/data/demo_session").send().await.assert_status(404);
    // And nothing is blocked.
    let admin = app.admin().await;
    assert!(app.get("/api/data/download_status").key(admin).send().await.ok_json().is_boolean());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_visitor_gets_a_ready_account_that_cannot_download_or_manage() {
    let app = demo_app(|_| {}).await;
    let client = format!("198.51.100.{}", app.tag);

    let status = app.get("/api/data/demo_status").send().await.ok_json();
    assert_eq!(status["enabled"], json!(true));
    assert_eq!(status["session_minutes"], json!(120));
    // The login page offers neither sign-up nor creating the admin.
    let self_service = app.get("/api/data/self_service_status").send().await.ok_json();
    assert_eq!(self_service["status"], json!(false));
    assert_eq!(self_service["first_admin_created"], json!(true));
    app.post("/api/data/create_first")
        .json(&json!({ "username": "intruder", "password": hash_password("x"), "email": "", "fullname": "" }))
        .send()
        .await
        .assert_status(403);

    let visitor = start(&app, &client).await;
    assert!(visitor.username.starts_with("demo-"));

    // Signed in, not an admin, already following the starter feed.
    let session = app.get("/api/data/demo_session").key(&visitor).send().await.ok_json();
    let expires_at = session["expires_at"].as_i64().expect("a demo account expires");
    let left = expires_at - chrono::Utc::now().timestamp();
    assert!((110 * 60..=121 * 60).contains(&left), "expires in {left}s");
    assert_eq!(
        int(&app, &format!(r#"SELECT CASE WHEN IsAdmin THEN 1 ELSE 0 END FROM "Users" WHERE UserID = {}"#, visitor.id)).await,
        Some(0)
    );
    let podcasts = app.podcasts(&visitor).await;
    assert_eq!(podcasts.len(), 1, "starter feed: {podcasts:?}");
    let pod = podcasts[0]["podcastid"].as_i64().expect("podcastid") as i32;
    let episode = app.episode_id(&visitor, pod, "Episode 1").await;

    // Downloads are off, and asking anyway is refused.
    assert_eq!(app.get("/api/data/download_status").key(&visitor).send().await.ok_json(), json!(false));
    for (path, body) in [
        ("/api/data/download_podcast", json!({ "episode_id": episode, "user_id": visitor.id })),
        ("/api/data/download_all_podcast", json!({ "podcast_id": pod, "user_id": visitor.id })),
        ("/api/data/bulk_download_episodes", json!({ "episode_ids": [episode], "user_id": visitor.id })),
        ("/api/data/import_opml", json!({ "podcasts": [], "user_id": visitor.id })),
        ("/api/data/create_api_key", json!({ "user_id": visitor.id })),
    ] {
        let resp = app.post(path).key(&visitor).json(&body).send().await;
        resp.assert_status(403);
        assert!(resp.text().contains("demo"), "{path}: {}", resp.text());
    }
    // Nor through the options for new and existing podcasts; the harmless ones do work.
    for (option, status) in [("auto_download", 403), ("trim_silence", 403), ("auto_queue", 200)] {
        let body = json!({ "user_id": visitor.id, "option": option, "enabled": true });
        app.put("/api/data/new_podcast_defaults").key(&visitor).json(&body).send().await.assert_status(status);
        app.post("/api/data/apply_option_to_podcasts").key(&visitor).json(&body).send().await.assert_status(status);
    }
    app.put(&format!("/api/data/set_password/{}", visitor.id))
        .key(&visitor)
        .json(&json!({ "hash_pw": hash_password("new") }))
        .send()
        .await
        .assert_status(403);
    assert_eq!(int(&app, r#"SELECT COUNT(*) FROM "DownloadedEpisodes""#).await, Some(0));

    // Listening still works.
    app.get("/api/data/get_podcast_details")
        .key(&visitor)
        .query("podcast_id", pod)
        .query("user_id", visitor.id)
        .send()
        .await
        .assert_ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn expired_accounts_are_deleted() {
    let app = demo_app(|_| {}).await;
    let old = start(&app, &format!("198.51.100.1{}", app.tag)).await;
    let current = start(&app, &format!("198.51.100.2{}", app.tag)).await;

    // The first visitor's session started three years ago.
    exec(&app, &format!(r#"UPDATE "APIKeys" SET Created = '2023-01-01 00:00:00' WHERE UserID = {}"#, old.id)).await;
    let deleted = pinepods_api::services::demo::reap_expired(&app.state).await.expect("reap");
    assert_eq!(deleted, 1);

    let users = |id: i32| format!(r#"SELECT COUNT(*) FROM "Users" WHERE UserID = {id}"#);
    assert_eq!(int(&app, &users(old.id)).await, Some(0));
    assert_eq!(int(&app, &users(current.id)).await, Some(1));
    app.get("/api/data/demo_session").key(&old).send().await.assert_status(401);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_demo_has_room_for_a_set_number_of_visitors() {
    let app = demo_app(|demo| {
        demo.max_sessions = 2;
        demo.sessions_per_ip_hour = 1;
        demo.seed_feeds.clear();
    })
    .await;
    let client = format!("203.0.113.{}", app.tag);
    start(&app, &client).await;
    // One per address an hour...
    app.post("/api/data/demo_session").header("x-forwarded-for", &client).send().await.assert_status(429);
    // ...and only so many at once.
    start(&app, &format!("{client}-b")).await;
    app.post("/api/data/demo_session")
        .header("x-forwarded-for", &format!("{client}-c"))
        .send()
        .await
        .assert_status(503);
}
