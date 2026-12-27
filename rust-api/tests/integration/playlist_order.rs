//! Smart playlists that take turns between their podcasts, or go by podcast priority.

use crate::harness::*;

const CLOCK: i64 = 1_000_000_000_000;

struct Lib {
    user: TestUser,
    pods: Vec<i32>,
}

/// Oldest to newest: A1 A2 B1 B2 B3 C1, as in the request.
async fn setup(app: &TestApp) -> Lib {
    let user = app.user("alternator").await;
    let mut age = 40;
    let mut pods = Vec::new();
    for (name, count) in [("A", 2), ("B", 3), ("C", 1)] {
        let mut feed = Feed::new(&format!("Show {name}"));
        for n in 1..=count {
            age -= 1;
            let at = chrono::Utc::now() - chrono::Duration::days(age);
            feed = feed.episode(Episode::new(n).title(&format!("{name}{n}")).pub_date(at).duration(Some(1000)));
        }
        pods.push(app.subscribe(&user, &app.feed(&format!("alt-{name}.xml"), &feed), count as usize).await);
    }
    Lib { user, pods }
}

async fn playlist(app: &TestApp, l: &Lib, overrides: Value) -> i32 {
    let mut body = json!({
        "user_id": l.user.id, "name": "Turns", "include_unplayed": true, "include_partially_played": true,
        "include_played": false, "sort_order": "date_asc", "group_by_podcast": false, "icon_name": "ph-playlist",
        "podcast_order": "alternate",
    });
    for (k, v) in overrides.as_object().unwrap() {
        body[k] = v.clone();
    }
    app.post("/api/data/create_playlist").key(&l.user).json(&body).send().await.ok_json()["playlist_id"].as_i64().unwrap()
        as i32
}

async fn page(app: &TestApp, l: &Lib, playlist: i32, limit: i32, offset: i32) -> Value {
    app.get("/api/data/get_playlist_episodes")
        .key(&l.user)
        .query("user_id", l.user.id)
        .query("playlist_id", playlist)
        .query("limit", limit)
        .query("offset", offset)
        .send()
        .await
        .ok_json()
}

fn titles(body: &Value) -> Vec<String> {
    body["episodes"].as_array().unwrap().iter().map(|e| e["episodetitle"].as_str().unwrap().to_string()).collect()
}

async fn order(app: &TestApp, l: &Lib, playlist: i32) -> Vec<String> {
    titles(&page(app, l, playlist, 100, 0).await)
}

async fn id(app: &TestApp, l: &Lib, title: &str) -> i32 {
    app.episode_id(&l.user, l.pods[(title.as_bytes()[0] - b'A') as usize], title).await
}

/// Report a position, observed `secs_ago` seconds ago.
async fn hear(app: &TestApp, l: &Lib, title: &str, position: f64, secs_ago: i64) {
    let episode_id = id(app, l, title).await;
    let update = json!([{ "episode_id": episode_id, "position": position, "at": CLOCK - secs_ago * 1000, "finished": position >= 1000.0 }]);
    app.post("/api/data/progress")
        .key(&l.user)
        .json(&json!({ "sent_at": CLOCK, "updates": update }))
        .send()
        .await
        .assert_ok();
}

async fn next(app: &TestApp, l: &Lib, playlist: i32, after: &str) -> Option<String> {
    let episode_id = id(app, l, after).await;
    let body = app
        .post("/api/data/get_next_playlist_episode")
        .key(&l.user)
        .json(&json!({ "episode_id": episode_id, "playlist_id": playlist, "user_id": l.user.id }))
        .send()
        .await
        .ok_json();
    body["episodetitle"].as_str().map(str::to_string)
}

/// Play through `playlist` from its top, asking for the next episode at the end of each. With
/// `reported`, the end of an episode is saved before the next one is asked for.
async fn play_through(app: &TestApp, l: &Lib, playlist: i32, reported: bool) -> Vec<String> {
    let mut played = Vec::new();
    let mut current = order(app, l, playlist).await.into_iter().next();
    while let Some(title) = current {
        let ago = 10_000 - 1000 * played.len() as i64;
        hear(app, l, &title, 300.0, ago + 500).await;
        if reported {
            hear(app, l, &title, 1000.0, ago).await;
        }
        current = next(app, l, playlist, &title).await;
        hear(app, l, &title, 1000.0, ago).await;
        played.push(title);
        assert!(played.len() <= 6, "{played:?}");
    }
    played
}

#[tokio::test(flavor = "multi_thread")]
async fn alternating_takes_one_of_each_podcast_in_turn() {
    let app = TestApp::new().await;
    let l = setup(&app).await;
    let oldest = playlist(&app, &l, json!({})).await;
    assert_eq!(order(&app, &l, oldest).await, ["A1", "B1", "C1", "A2", "B2", "B3"]);
    let newest = playlist(&app, &l, json!({ "name": "Newest", "sort_order": "date_desc" })).await;
    assert_eq!(order(&app, &l, newest).await, ["C1", "B3", "A2", "B2", "A1", "B1"]);
    // It wins over grouping, which would undo it.
    let grouped = playlist(&app, &l, json!({ "name": "Grouped", "group_by_podcast": true })).await;
    assert_eq!(order(&app, &l, grouped).await, ["A1", "B1", "C1", "A2", "B2", "B3"]);
    let plain = playlist(&app, &l, json!({ "name": "Plain", "podcast_order": null })).await;
    assert_eq!(order(&app, &l, plain).await, ["A1", "A2", "B1", "B2", "B3", "C1"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn pages_limits_and_previews_follow_the_alternating_order() {
    let app = TestApp::new().await;
    let l = setup(&app).await;
    let all = playlist(&app, &l, json!({})).await;
    let mut paged = Vec::new();
    for offset in [0, 2, 4] {
        paged.extend(titles(&page(&app, &l, all, 2, offset).await));
    }
    assert_eq!(paged, ["A1", "B1", "C1", "A2", "B2", "B3"]);

    let capped = playlist(&app, &l, json!({ "name": "Capped", "max_episodes": 4 })).await;
    let first = page(&app, &l, capped, 3, 0).await;
    assert_eq!(titles(&first), ["A1", "B1", "C1"]);
    assert_eq!(first["total"], 4);
    assert_eq!(first["stats"]["podcast_count"], 3);
    assert_eq!(first["stats"]["total_seconds"], 4000);
    assert_eq!(first["playlist_info"]["podcast_order"], "alternate");
    assert_eq!(titles(&page(&app, &l, capped, 3, 3).await), ["A2"]);

    let list = app.get("/api/data/get_playlists").key(&l.user).query("user_id", l.user.id).send().await.ok_json();
    let mine = list["playlists"].as_array().unwrap().iter().find(|p| p["playlist_id"] == capped).unwrap().clone();
    assert_eq!(mine["podcast_order"], "alternate");
    let previews: Vec<&str> =
        mine["preview_episodes"].as_array().unwrap().iter().map(|e| e["title"].as_str().unwrap()).collect();
    assert_eq!(previews, ["A1", "B1", "C1"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn playing_through_keeps_taking_turns() {
    let full = ["A1", "B1", "C1", "A2", "B2", "B3"];
    // Whether or not played and started episodes stay listed, and whichever request gets there first.
    for (partial, played, reported) in
        [(true, false, true), (true, false, false), (false, false, true), (true, true, true), (true, true, false)]
    {
        let app = TestApp::new().await;
        let l = setup(&app).await;
        let p = playlist(&app, &l, json!({ "include_partially_played": partial, "include_played": played })).await;
        assert_eq!(play_through(&app, &l, p, reported).await, full, "partial={partial} played={played} reported={reported}");
    }
    let app = TestApp::new().await;
    let l = setup(&app).await;
    let p = playlist(&app, &l, json!({ "max_episodes": 2 })).await;
    assert_eq!(play_through(&app, &l, p, true).await, full, "played episodes make room under a limit");
}

#[tokio::test(flavor = "multi_thread")]
async fn listening_moves_nothing_until_an_episode_leaves_the_list() {
    let app = TestApp::new().await;
    let l = setup(&app).await;
    let p = playlist(&app, &l, json!({})).await;
    hear(&app, &l, "A1", 300.0, 60).await;
    assert_eq!(order(&app, &l, p).await, ["A1", "B1", "C1", "A2", "B2", "B3"]);
    hear(&app, &l, "A1", 1000.0, 50).await;
    assert_eq!(order(&app, &l, p).await, ["B1", "C1", "A2", "B2", "B3"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn playlists_go_by_podcast_priority() {
    let app = TestApp::new().await;
    let l = setup(&app).await;
    for (pod, priority) in [(l.pods[1], 2), (l.pods[0], -1)] {
        app.post("/api/data/set_podcast_priority")
            .key(&l.user)
            .json(&json!({ "user_id": l.user.id, "podcast_id": pod, "priority": priority }))
            .send()
            .await
            .assert_ok();
    }
    let p = playlist(&app, &l, json!({ "podcast_order": "priority", "sort_order": "date_desc" })).await;
    assert_eq!(order(&app, &l, p).await, ["B3", "B2", "B1", "C1", "A2", "A1"]);

    // Editing it back to a plain playlist.
    let edit = json!({
        "user_id": l.user.id, "playlist_id": p, "name": "Turns", "include_unplayed": true,
        "include_partially_played": true, "include_played": false, "sort_order": "duration_asc",
        "group_by_podcast": false, "icon_name": "ph-playlist", "podcast_order": "alternate"
    });
    let update = |body: Value| app.request(axum::http::Method::PATCH, "/api/data/update_playlist").key(&l.user).json(&body).send();
    update(edit.clone()).await.assert_ok();
    assert_eq!(order(&app, &l, p).await.len(), 6);
    let mut plain = edit;
    plain["sort_order"] = json!("date_asc");
    plain.as_object_mut().unwrap().remove("podcast_order");
    update(plain).await.assert_ok();
    assert_eq!(order(&app, &l, p).await, ["A1", "A2", "B1", "B2", "B3", "C1"]);
}
