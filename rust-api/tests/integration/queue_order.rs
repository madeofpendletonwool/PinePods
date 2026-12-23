//! Shuffling and sorting the queue on the server, and the setting that stops it from playing on.

use crate::harness::*;

/// Three episodes of show A, two of show B and a YouTube video, queued newest A first. Returns
/// the entries as (id, is_youtube), named A1..A3 (A3 newest), B1..B2 and V.
struct Mixed {
    user: TestUser,
    a: Vec<(i32, bool)>,
    b: Vec<(i32, bool)>,
    v: (i32, bool),
}

async fn mixed(app: &TestApp) -> Mixed {
    let user = app.user("sorter").await;
    let day = |d: i64| chrono::Utc::now() - chrono::Duration::days(d);
    let ep = |n: u32, d: i64, secs: u32| Episode::new(n).pub_date(day(d)).duration(Some(secs));
    // Oldest to newest: A1 B1 A2 B2 (V) A3.
    let feed_a = Feed::new("Show A").episode(ep(1, 20, 3000)).episode(ep(2, 12, 1000)).episode(ep(3, 2, 2000));
    let feed_b = Feed::new("Show B").episode(ep(11, 15, 500)).episode(ep(12, 8, 4000));
    let pod_a = app.subscribe(&user, &app.feed("order-a.xml", &feed_a), 3).await;
    let pod_b = app.subscribe(&user, &app.feed("order-b.xml", &feed_b), 2).await;
    let mut a = Vec::new();
    for n in 1..=3 {
        a.push((app.episode_id(&user, pod_a, &format!("Episode {n}")).await, false));
    }
    let mut b = Vec::new();
    for n in 11..=12 {
        b.push((app.episode_id(&user, pod_b, &format!("Episode {n}")).await, false));
    }
    let channel = app.youtube_channel("order").video(1, 5);
    app.publish_channel(&channel);
    let pod_v = app.subscribe_channel(&user, &channel, 30).await;
    let video = int(app, &format!(r#"SELECT VideoID FROM "YouTubeVideos" WHERE PodcastID = {pod_v}"#)).await.unwrap();
    let v = (video as i32, true);
    for (id, is_youtube) in [a[2], a[1], a[0], b[1], b[0], v] {
        app.post("/api/data/queue_pod")
            .key(&user)
            .json(&json!({ "episode_id": id, "user_id": user.id, "is_youtube": is_youtube, "position": "bottom" }))
            .send()
            .await
            .assert_ok();
    }
    Mixed { user, a, b, v }
}

fn entries(body: &Value) -> Vec<(i32, bool)> {
    let rows = body["data"].as_array().unwrap();
    let positions: Vec<i64> = rows.iter().map(|e| e["queueposition"].as_i64().unwrap()).collect();
    assert_eq!(positions, (1..=rows.len() as i64).collect::<Vec<_>>());
    rows.iter().map(|e| (e["episodeid"].as_i64().unwrap() as i32, e["is_youtube"].as_bool().unwrap())).collect()
}

async fn stored(app: &TestApp, user: &TestUser) -> Vec<(i32, bool)> {
    entries(&app.get("/api/data/get_queued_episodes").key(user).query("user_id", user.id).send().await.ok_json())
}

async fn sort(app: &TestApp, user: &TestUser, mut options: Value) -> Vec<(i32, bool)> {
    options["user_id"] = json!(user.id);
    entries(&app.post("/api/data/sort_queue").key(user).json(&options).send().await.ok_json())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_queue_sorts_by_date_length_and_podcast() {
    let app = TestApp::new().await;
    let Mixed { user, a, b, v } = mixed(&app).await;

    let by_date = [a[0], b[0], a[1], b[1], v, a[2]];
    assert_eq!(sort(&app, &user, json!({ "order": "date_asc" })).await, by_date);
    assert_eq!(stored(&app, &user).await, by_date, "the new order is saved");
    let newest: Vec<_> = by_date.iter().rev().copied().collect();
    assert_eq!(sort(&app, &user, json!({ "order": "date_desc" })).await, newest);

    // The video is 601 seconds long.
    let shortest = [b[0], v, a[1], a[2], a[0], b[1]];
    assert_eq!(sort(&app, &user, json!({ "order": "duration_asc" })).await, shortest);
    let longest: Vec<_> = shortest.iter().rev().copied().collect();
    assert_eq!(sort(&app, &user, json!({ "order": "duration_desc" })).await, longest);

    // Grouping alone keeps the order inside each podcast; with a sort, each group is sorted.
    assert_eq!(
        sort(&app, &user, json!({ "group_by_podcast": true })).await,
        [b[1], b[0], a[0], a[2], a[1], v]
    );
    assert_eq!(
        sort(&app, &user, json!({ "order": "date_asc", "group_by_podcast": true })).await,
        [a[0], a[1], a[2], b[0], b[1], v]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn shuffles_keep_every_entry_and_the_playing_episode_in_place() {
    let app = TestApp::new().await;
    let Mixed { user, a, b, v } = mixed(&app).await;
    let mut all = stored(&app, &user).await;
    all.sort();

    for order in ["shuffle", "smart_shuffle", "date_asc"] {
        let playing = stored(&app, &user).await[0];
        let result =
            sort(&app, &user, json!({ "order": order, "playing_episode_id": playing.0, "playing_is_youtube": playing.1 }))
                .await;
        assert_eq!(result[0], playing, "{order}");
        assert_eq!(stored(&app, &user).await, result, "{order}");
        let mut sorted = result;
        sorted.sort();
        assert_eq!(sorted, all, "{order}");
    }

    // Nothing playing: 3 of A take every other slot, 2 of B and the video fill the rest.
    assert_eq!(sort(&app, &user, json!({ "order": "smart_shuffle" })).await, [b[0], a[0], v, a[1], b[1], a[2]]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_episode_playing_on_another_device_keeps_its_place() {
    let app = TestApp::new().await;
    let Mixed { user, a, b, v } = mixed(&app).await;
    let phone = serde_json::from_value(json!({
        "user_id": user.id, "device_id": "phone", "device_name": "Phone", "device_type": "mobile",
        "episode_id": a[2].0, "is_youtube": false, "title": "Episode 3", "artwork": "",
        "position_sec": 10.0, "duration_sec": 2000.0, "playing": true, "speed": 1.0, "updated_at": 0
    }));
    app.state.redis_client.upsert_now_playing(user.id, phone.unwrap()).await.unwrap();
    assert_eq!(sort(&app, &user, json!({ "order": "date_asc" })).await, [a[2], a[0], b[0], a[1], b[1], v]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_preview_changes_nothing_and_partial_reorders_leave_the_rest_alone() {
    let app = TestApp::new().await;
    let Mixed { user, a, b, v } = mixed(&app).await;
    let before = stored(&app, &user).await;
    let preview = sort(&app, &user, json!({ "order": "date_asc", "preview": true })).await;
    assert_eq!(preview, [a[0], b[0], a[1], b[1], v, a[2]]);
    assert_eq!(stored(&app, &user).await, before);

    // Queue is A3 A2 A1 B2 B1 V. Swapping two leaves the other four where they were.
    app.post("/api/data/reorder_queue")
        .key(&user)
        .query("user_id", user.id)
        .json(&json!({ "episodes": [
            { "episode_id": v.0, "is_youtube": true }, { "episode_id": a[1].0, "is_youtube": false }
        ] }))
        .send()
        .await
        .assert_ok();
    assert_eq!(stored(&app, &user).await, [a[2], v, a[0], b[1], b[0], a[1]]);
}

#[tokio::test(flavor = "multi_thread")]
async fn sorting_an_empty_or_someone_elses_queue() {
    let app = TestApp::new().await;
    let user = app.user("owner").await;
    let other = app.user("snoop").await;
    assert!(sort(&app, &user, json!({ "order": "smart_shuffle" })).await.is_empty());
    app.post("/api/data/sort_queue")
        .key(&other)
        .json(&json!({ "user_id": user.id, "order": "shuffle" }))
        .send()
        .await
        .assert_status(403);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_queue_plays_on_unless_the_user_turns_it_off() {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let other = app.user("snoop").await;
    let path = format!("/api/data/get_auto_play_queue/{}", user.id);
    let set = |who: &TestUser, enabled: bool| {
        app.put("/api/data/update_auto_play_queue").key(who).json(&json!({ "user_id": user.id, "enabled": enabled }))
    };

    assert_eq!(app.get(&path).key(&user).send().await.ok_json()["enabled"], true, "on by default");
    set(&user, false).send().await.assert_ok();
    assert_eq!(app.get(&path).key(&user).send().await.ok_json()["enabled"], false);
    let theirs = format!("/api/data/get_auto_play_queue/{}", other.id);
    assert_eq!(app.get(&theirs).key(&other).send().await.ok_json()["enabled"], true, "per user");

    app.get(&path).key(&other).send().await.assert_status(403);
    set(&other, true).send().await.assert_status(403);
    set(&user, true).send().await.assert_ok();
    assert_eq!(app.get(&path).key(&user).send().await.ok_json()["enabled"], true);
}
