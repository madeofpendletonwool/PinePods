//! Podcast priority: where auto-queued episodes land, sorting by it, and the setting itself.

use crate::harness::*;

/// A show with one episode and auto-queue on. `Episode {n}` arrives with `release`.
struct Show {
    path: String,
    feed: Feed,
    pod: i32,
}

fn day(d: i64) -> chrono::DateTime<chrono::Utc> {
    chrono::Utc::now() - chrono::Duration::days(d)
}

async fn show(app: &TestApp, user: &TestUser, name: &str) -> Show {
    let path = format!("prio-{name}.xml");
    let feed = Feed::new(name).episode(Episode::new(1).title(&format!("{name}1")).pub_date(day(30)));
    let pod = app.subscribe(user, &app.feed(&path, &feed), 1).await;
    app.post("/api/data/enable_auto_queue")
        .key(user)
        .json(&json!({ "user_id": user.id, "podcast_id": pod, "auto_queue": true }))
        .send()
        .await
        .assert_ok();
    Show { path, feed, pod }
}

async fn release(app: &TestApp, show: &mut Show, name: &str, n: u32) {
    show.feed = show.feed.clone().episode(Episode::new(n).title(&format!("{name}{n}")).pub_date(day(20 - n as i64)));
    app.feed(&show.path, &show.feed);
    set_next_refresh(app, show.pod, "2000-01-01 00:00:00").await;
    assert_eq!(pinepods_api::handlers::refresh::refresh_due_podcasts(&app.state).await.unwrap(), 1);
}

async fn set_priority(app: &TestApp, user: &TestUser, pod: i32, priority: i32) -> http::TestResponse {
    app.post("/api/data/set_podcast_priority")
        .key(user)
        .json(&json!({ "user_id": user.id, "podcast_id": pod, "priority": priority }))
        .send()
        .await
}

async fn priority(app: &TestApp, user: &TestUser, pod: i32) -> i64 {
    let ids = json!({ "user_id": user.id, "podcast_id": pod });
    app.post("/api/data/get_auto_queue_status").key(user).json(&ids).send().await.ok_json()["priority"].as_i64().unwrap()
}

fn titles(body: &Value) -> Vec<String> {
    let rows = body["data"].as_array().unwrap();
    let positions: Vec<i64> = rows.iter().map(|e| e["queueposition"].as_i64().unwrap()).collect();
    assert_eq!(positions, (1..=rows.len() as i64).collect::<Vec<_>>());
    rows.iter().map(|e| e["episodetitle"].as_str().unwrap().to_string()).collect()
}

async fn queue(app: &TestApp, user: &TestUser) -> Vec<String> {
    titles(&app.get("/api/data/get_queued_episodes").key(user).query("user_id", user.id).send().await.ok_json())
}

async fn bump(app: &TestApp, user: &TestUser, episode_id: i32) {
    app.post("/api/data/queue_bump")
        .key(user)
        .json(&json!({ "episode_id": episode_id, "user_id": user.id, "is_youtube": false }))
        .send()
        .await
        .assert_ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn without_priorities_new_episodes_still_go_last() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let mut a = show(&app, &user, "A").await;
    let mut b = show(&app, &user, "B").await;
    assert_eq!(priority(&app, &user, a.pod).await, 0);
    release(&app, &mut a, "A", 2).await;
    release(&app, &mut b, "B", 2).await;
    release(&app, &mut a, "A", 3).await;
    assert_eq!(queue(&app, &user).await, ["A2", "B2", "A3"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn new_episodes_go_above_lower_priorities_but_under_the_playing_one() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let mut high = show(&app, &user, "H").await;
    let mut normal = show(&app, &user, "N").await;
    let mut low = show(&app, &user, "L").await;
    set_priority(&app, &user, high.pod, 2).await.assert_ok();
    set_priority(&app, &user, low.pod, -1).await.assert_ok();

    release(&app, &mut low, "L", 2).await;
    release(&app, &mut normal, "N", 2).await;
    release(&app, &mut high, "H", 2).await;
    release(&app, &mut normal, "N", 3).await;
    release(&app, &mut high, "H", 3).await;
    assert_eq!(queue(&app, &user).await, ["H2", "H3", "N2", "N3", "L2"]);

    // Playing the low one moves it to the top. A phone says so.
    let l2 = app.episode_id(&user, low.pod, "L2").await;
    bump(&app, &user, l2).await;
    let phone = serde_json::from_value(json!({
        "user_id": user.id, "device_id": "phone", "device_name": "Phone", "device_type": "mobile",
        "episode_id": l2, "is_youtube": false, "title": "L2", "artwork": "",
        "position_sec": 10.0, "duration_sec": 2000.0, "playing": true, "speed": 1.0, "updated_at": 0
    }));
    app.state.redis_client.upsert_now_playing(user.id, phone.unwrap()).await.unwrap();
    release(&app, &mut high, "H", 4).await;
    assert_eq!(queue(&app, &user).await, ["L2", "H2", "H3", "H4", "N2", "N3"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_started_episode_at_the_front_stays_there_when_no_device_reports_it() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let mut high = show(&app, &user, "H").await;
    let mut normal = show(&app, &user, "N").await;
    set_priority(&app, &user, high.pod, 1).await.assert_ok();
    release(&app, &mut normal, "N", 2).await;
    release(&app, &mut normal, "N", 3).await;
    let n2 = app.episode_id(&user, normal.pod, "N2").await;
    app.post("/api/data/record_listen_duration")
        .key(&user)
        .json(&json!({ "episode_id": n2, "user_id": user.id, "listen_duration": 60.0 }))
        .send()
        .await
        .assert_ok();
    release(&app, &mut high, "H", 2).await;
    assert_eq!(queue(&app, &user).await, ["N2", "H2", "N3"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_queue_sorts_by_priority() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let high = show(&app, &user, "H").await;
    let normal = show(&app, &user, "N").await;
    let low = show(&app, &user, "L").await;
    for s in [&low, &normal, &high] {
        let title = if s.pod == low.pod { "L1" } else if s.pod == normal.pod { "N1" } else { "H1" };
        let id = app.episode_id(&user, s.pod, title).await;
        app.post("/api/data/queue_pod")
            .key(&user)
            .json(&json!({ "episode_id": id, "user_id": user.id, "is_youtube": false, "position": "bottom" }))
            .send()
            .await
            .assert_ok();
    }
    // Setting a priority leaves the queue as it is.
    set_priority(&app, &user, high.pod, 1).await.assert_ok();
    set_priority(&app, &user, low.pod, -2).await.assert_ok();
    assert_eq!(queue(&app, &user).await, ["L1", "N1", "H1"]);
    let body = app
        .post("/api/data/sort_queue")
        .key(&user)
        .json(&json!({ "user_id": user.id, "order": "priority" }))
        .send()
        .await
        .ok_json();
    assert_eq!(titles(&body), ["H1", "N1", "L1"]);
    assert_eq!(queue(&app, &user).await, ["H1", "N1", "L1"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_priority_setting_is_checked_and_private() {
    let app = TestApp::new().await;
    let user = app.user("owner").await;
    let other = app.user("snoop").await;
    let s = show(&app, &user, "A").await;
    set_priority(&app, &user, s.pod, -2).await.assert_ok();
    assert_eq!(priority(&app, &user, s.pod).await, -2);
    set_priority(&app, &user, s.pod, 3).await.assert_status(400);
    set_priority(&app, &other, s.pod, 1).await.assert_status(404);
    app.post("/api/data/set_podcast_priority")
        .key(&other)
        .json(&json!({ "user_id": user.id, "podcast_id": s.pod, "priority": 1 }))
        .send()
        .await
        .assert_status(403);
    assert_eq!(priority(&app, &user, s.pod).await, -2);

    rerun_migrations(&app, &["141", "142"]).await;
    assert_eq!(priority(&app, &user, s.pod).await, -2, "the migrations can run again");
}
