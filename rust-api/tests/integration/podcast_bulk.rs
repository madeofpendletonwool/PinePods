//! Changing several podcasts, or marking several episodes unplayed, in one go.

use crate::harness::*;

async fn follow(app: &TestApp, user: &TestUser, name: &str) -> i32 {
    let url = app.feed(&format!("{name}.xml"), &Feed::with_episodes(name, 2));
    app.subscribe(user, &url, 2).await
}

async fn flag(app: &TestApp, pod: i32, column: &str) -> i64 {
    int(app, &format!(r#"SELECT COUNT(*) FROM "Podcasts" WHERE PodcastID = {pod} AND {column}"#)).await.unwrap()
}

async fn update(app: &TestApp, user: &TestUser, body: Value) -> http::TestResponse {
    app.post("/api/data/podcasts/bulk_update").key(user).json(&body).send().await
}

fn listed(podcasts: &[Value], pod: i32) -> &Value {
    podcasts.iter().find(|p| p["podcastid"] == pod).unwrap_or_else(|| panic!("{pod} not in {podcasts:#?}"))
}

fn has_category(podcast: &Value, name: &str) -> bool {
    podcast["categories"].as_object().is_some_and(|c| c.values().any(|v| v == name))
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_change_on_the_chosen_podcasts_only() {
    let app = TestApp::new().await;
    let user = app.user("tidy").await;
    let (a, b, c) = (follow(&app, &user, "a").await, follow(&app, &user, "b").await, follow(&app, &user, "c").await);

    let body = update(&app, &user, json!({
        "podcast_ids": [a, b, a],
        "favorite": true,
        "add_category": " Mornings ",
        "auto_download": true,
        "auto_queue": true,
        "auto_refresh": false,
        "inbox": false,
        "notifications": true,
    })).await.ok_json();
    assert_eq!(body["podcast_ids"].as_array().unwrap().len(), 2, "{body}");

    let podcasts = app.podcasts(&user).await;
    for (pod, changed) in [(a, 1), (b, 1), (c, 0)] {
        for column in ["IsFavorite", "AutoDownload", "AutoQueue", "NotificationsEnabled", "NOT RefreshPodcast", "NOT InboxEnabled"] {
            assert_eq!(flag(&app, pod, column).await, changed, "{column} of {pod}");
        }
        assert_eq!(has_category(listed(&podcasts, pod), "Mornings"), changed == 1);
    }

    // What isn't named stays.
    update(&app, &user, json!({ "podcast_ids": [a], "favorite": false })).await.assert_ok();
    assert_eq!(flag(&app, a, "IsFavorite").await, 0);
    assert_eq!(flag(&app, a, "AutoDownload").await, 1);
    update(&app, &user, json!({ "podcast_ids": [a], "add_category": "  " })).await.assert_status(400);
}

#[tokio::test(flavor = "multi_thread")]
async fn several_podcasts_can_be_unsubscribed() {
    let app = TestApp::new().await;
    let user = app.user("tidy").await;
    let (a, b, c) = (follow(&app, &user, "a").await, follow(&app, &user, "b").await, follow(&app, &user, "c").await);
    app.post("/api/data/podcasts/bulk_remove").key(&user).json(&json!({ "podcast_ids": [a, c] })).send().await.assert_ok();
    let left = app.podcasts(&user).await;
    assert_eq!(left.iter().map(|p| p["podcastid"].as_i64().unwrap() as i32).collect::<Vec<_>>(), [b]);
}

#[tokio::test(flavor = "multi_thread")]
async fn too_many_podcasts_are_refused() {
    let app = TestApp::new().await;
    let user = app.user("tidy").await;
    let pod = follow(&app, &user, "a").await;
    let ids = |count: usize| json!({ "podcast_ids": vec![pod; count], "favorite": true });
    for path in ["bulk_update", "bulk_remove"] {
        app.post(&format!("/api/data/podcasts/{path}")).key(&user).json(&ids(1001)).send().await.assert_status(400);
    }
    assert_eq!(flag(&app, pod, "IsFavorite").await, 0);
    update(&app, &user, ids(1000)).await.assert_ok();
    assert_eq!(flag(&app, pod, "IsFavorite").await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn someone_elses_podcast_stops_the_whole_change() {
    let app = TestApp::new().await;
    let user = app.user("tidy").await;
    let other = app.user("other").await;
    let mine = follow(&app, &user, "mine").await;
    let theirs = follow(&app, &other, "theirs").await;

    update(&app, &user, json!({ "podcast_ids": [mine, theirs], "favorite": true })).await.assert_status(404);
    app.post("/api/data/podcasts/bulk_remove")
        .key(&user)
        .json(&json!({ "podcast_ids": [mine, theirs] }))
        .send()
        .await
        .assert_status(404);
    for (u, pod) in [(&user, mine), (&other, theirs)] {
        assert_eq!(flag(&app, pod, "IsFavorite").await, 0);
        assert_eq!(app.podcasts(u).await.len(), 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn episodes_can_be_marked_unplayed_together() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let other = app.user("other").await;
    let pod = follow(&app, &user, "show").await;
    let eps = [app.episode_id(&user, pod, "Episode 1").await, app.episode_id(&user, pod, "Episode 2").await];
    let mark = |u: &TestUser, path: &str, id: i32| {
        app.post(&format!("/api/data/{path}"))
            .key(u)
            .json(&json!({ "episode_ids": eps, "user_id": id, "is_youtube": false }))
    };
    let done = || async {
        app.episodes(&user, pod).await.iter().filter(|e| e["Completed"] == true || e["completed"] == true).count()
    };
    mark(&user, "bulk_mark_episodes_completed", user.id).send().await.assert_ok();
    assert_eq!(done().await, 2);

    mark(&other, "bulk_mark_episodes_uncompleted", user.id).send().await.assert_status(403);
    let resp = mark(&other, "bulk_mark_episodes_uncompleted", other.id).send().await;
    assert!(!resp.is_success(), "got {}", resp.status);
    assert_eq!(done().await, 2);

    let body = mark(&user, "bulk_mark_episodes_uncompleted", user.id).send().await.ok_json();
    assert_eq!(body["processed_count"], 2, "{body}");
    assert_eq!(done().await, 0);
}
