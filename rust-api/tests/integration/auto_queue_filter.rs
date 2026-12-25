//! The per-podcast filter on auto-queue: what it leaves out of the queue when a refresh finds new
//! episodes, and the setting itself.

use crate::harness::*;

/// A subscribed show with one old episode and auto-queue on.
async fn show(app: &TestApp, user: &TestUser, path: &str) -> (Feed, i32) {
    let feed = Feed::with_episodes("Show", 1);
    let pod = app.subscribe(user, &app.feed(path, &feed), 1).await;
    app.post("/api/data/enable_auto_queue")
        .key(user)
        .json(&json!({ "user_id": user.id, "podcast_id": pod, "auto_queue": true }))
        .send()
        .await
        .assert_ok();
    (feed, pod)
}

/// Publish `episodes` (title, seconds; `None` for no length at all) and run the due refresh.
async fn release(app: &TestApp, path: &str, mut feed: Feed, pod: i32, episodes: &[(&str, Option<u32>)]) {
    for (n, (title, seconds)) in (2..).zip(episodes) {
        let mut episode = Episode::new(n).title(title).duration(*seconds);
        if seconds.is_none() {
            // The server guesses a length from a file size.
            episode.enclosure_len = 0;
        }
        feed = feed.episode(episode);
    }
    app.feed(path, &feed);
    set_next_refresh(app, pod, "2000-01-01 00:00:00").await;
    assert_eq!(pinepods_api::handlers::refresh::refresh_due_podcasts(&app.state).await.unwrap(), 1);
}

async fn set_filter(app: &TestApp, user: &TestUser, pod: i32, filter: Value) -> http::TestResponse {
    let mut body = json!({ "user_id": user.id, "podcast_id": pod });
    body.as_object_mut().unwrap().extend(filter.as_object().unwrap().clone());
    app.post("/api/data/set_auto_queue_filter").key(user).json(&body).send().await
}

async fn filter(app: &TestApp, user: &TestUser, pod: i32) -> Value {
    let ids = json!({ "user_id": user.id, "podcast_id": pod });
    app.post("/api/data/get_auto_queue_status").key(user).json(&ids).send().await.ok_json()["filter"].clone()
}

async fn queue(app: &TestApp, user: &TestUser) -> Vec<String> {
    let body = app.get("/api/data/get_queued_episodes").key(user).query("user_id", user.id).send().await.ok_json();
    body["data"].as_array().unwrap().iter().map(|e| e["episodetitle"].as_str().unwrap().to_string()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_filter_every_new_episode_is_queued() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let (feed, pod) = show(&app, &user, "show.xml").await;
    assert_eq!(filter(&app, &user, pod).await, json!({ "skip_phrases": [], "min_minutes": null, "max_minutes": null }));
    release(&app, "show.xml", feed, pod, &[("Best of 2026", Some(30)), ("Long one", Some(20_000)), ("Untimed", None)]).await;
    assert_eq!(queue(&app, &user).await, ["Best of 2026", "Long one", "Untimed"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn episodes_with_a_skipped_phrase_stay_out_of_the_queue_but_in_the_feed() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let (feed, pod) = show(&app, &user, "show.xml").await;
    set_filter(&app, &user, pod, json!({ "skip_phrases": ["best of", "Rediffusion", "été"] })).await.assert_ok();
    let episodes = [
        ("Journal 1", Some(1800)),
        ("The BEST OF December", Some(1800)),
        ("[rediffusion] Journal 1", Some(1800)),
        ("Spécial ÉTÉ", Some(1800)),
        ("Journal 2", Some(1800)),
    ];
    release(&app, "show.xml", feed, pod, &episodes).await;
    assert_eq!(queue(&app, &user).await, ["Journal 1", "Journal 2"]);
    for (title, _) in episodes {
        app.episode_id(&user, pod, title).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn length_limits_leave_out_short_and_long_episodes_but_not_untimed_ones() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let (feed, pod) = show(&app, &user, "show.xml").await;
    set_filter(&app, &user, pod, json!({ "min_minutes": 10, "max_minutes": 60 })).await.assert_ok();
    let episodes = [
        ("Trailer", Some(599)),
        ("Ten minutes", Some(600)),
        ("Untimed", None),
        ("An hour", Some(3600)),
        ("Marathon", Some(3601)),
    ];
    release(&app, "show.xml", feed, pod, &episodes).await;
    let untimed = app.episode_id(&user, pod, "Untimed").await;
    let stored = int(&app, &format!(r#"SELECT EpisodeDuration FROM "Episodes" WHERE EpisodeID = {untimed}"#)).await;
    assert_eq!(stored, Some(0), "the server doesn't know this one's length");
    assert_eq!(queue(&app, &user).await, ["Ten minutes", "Untimed", "An hour"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn subscribers_of_one_feed_have_their_own_filters() {
    let app = TestApp::new().await;
    let (picky, other) = (app.user("picky").await, app.user("other").await);
    let (feed, pod) = show(&app, &picky, "show.xml").await;
    let (_, others) = show(&app, &other, "show.xml").await;
    set_filter(&app, &picky, pod, json!({ "skip_phrases": ["rerun"] })).await.assert_ok();
    set_next_refresh(&app, others, "2000-01-01 00:00:00").await;
    release(&app, "show.xml", feed, pod, &[("Rerun", Some(900)), ("Fresh", Some(900))]).await;
    assert_eq!(queue(&app, &picky).await, ["Fresh"]);
    assert_eq!(queue(&app, &other).await, ["Rerun", "Fresh"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn queueing_a_left_out_episode_yourself_still_works() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let (feed, pod) = show(&app, &user, "show.xml").await;
    set_filter(&app, &user, pod, json!({ "skip_phrases": ["best of"] })).await.assert_ok();
    release(&app, "show.xml", feed, pod, &[("Best of", Some(900))]).await;
    assert!(queue(&app, &user).await.is_empty());
    let id = app.episode_id(&user, pod, "Best of").await;
    app.post("/api/data/queue_pod")
        .key(&user)
        .json(&json!({ "episode_id": id, "user_id": user.id, "is_youtube": false }))
        .send()
        .await
        .assert_ok();
    assert_eq!(queue(&app, &user).await, ["Best of"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_filter_setting_is_checked_and_private() {
    let app = TestApp::new().await;
    let user = app.user("owner").await;
    let other = app.user("snoop").await;
    let (_, pod) = show(&app, &user, "show.xml").await;

    let saved = json!({ "skip_phrases": ["best of", "a, \"b\""], "min_minutes": 5, "max_minutes": null });
    let sent = json!({ "skip_phrases": [" best of ", "", "BEST OF", "a, \"b\""], "min_minutes": 5, "max_minutes": 0 });
    assert_eq!(set_filter(&app, &user, pod, sent).await.ok_json(), saved);
    assert_eq!(filter(&app, &user, pod).await, saved);

    set_filter(&app, &user, pod, json!({ "min_minutes": 20, "max_minutes": 10 })).await.assert_status(400);
    set_filter(&app, &user, pod, json!({ "min_minutes": -1 })).await.assert_status(400);
    set_filter(&app, &user, pod, json!({ "skip_phrases": ["x".repeat(101)] })).await.assert_status(400);
    let many: Vec<String> = (0..51).map(|n| format!("phrase {n}")).collect();
    set_filter(&app, &user, pod, json!({ "skip_phrases": many })).await.assert_status(400);
    set_filter(&app, &other, pod, json!({ "min_minutes": 1 })).await.assert_status(404);
    app.post("/api/data/set_auto_queue_filter")
        .key(&other)
        .json(&json!({ "user_id": user.id, "podcast_id": pod, "min_minutes": 1 }))
        .send()
        .await
        .assert_status(403);
    assert_eq!(filter(&app, &user, pod).await, saved);

    rerun_migrations(&app, &["150"]).await;
    assert_eq!(filter(&app, &user, pod).await, saved, "the migration can run again");

    let none = json!({ "skip_phrases": [], "min_minutes": null, "max_minutes": null });
    assert_eq!(set_filter(&app, &user, pod, json!({})).await.ok_json(), none);
    assert_eq!(filter(&app, &user, pod).await, none);
}
