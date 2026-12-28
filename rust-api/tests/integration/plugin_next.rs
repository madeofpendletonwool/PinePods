//! What a plugin is told to play after an episode. That casting goes by the same answer is in
//! cast.rs.

use std::collections::BTreeMap;

use pinepods_api::database::DatabasePool;
use pinepods_api::services::plugins::Scope;
use sqlx::Row;

use crate::harness::*;

struct Listener {
    app: TestApp,
    user: TestUser,
    plugin: TestPlugin,
    pod: i32,
    /// Episode ids, oldest first.
    eps: Vec<i32>,
}

async fn listener(n: u32) -> Listener {
    let app = TestApp::new().await;
    let user = app.user("listener").await;
    let (pod, eps) = show(&app, &user, n).await;
    let plugin = app.plugin(&user, &[Scope::Queue]).await;
    Listener { app, user, plugin, pod, eps }
}

async fn show(app: &TestApp, user: &TestUser, n: u32) -> (i32, Vec<i32>) {
    let name = format!("Show {}", user.id);
    let pod = app.subscribe(user, &app.feed(&format!("show-{}.xml", user.id), &Feed::with_episodes(&name, n)), n as usize).await;
    let mut eps = Vec::new();
    for i in 1..=n {
        eps.push(app.episode_id(user, pod, &format!("Episode {i}")).await);
    }
    (pod, eps)
}

async fn video(app: &TestApp, user: &TestUser, name: &str) -> i32 {
    let channel = app.youtube_channel(name).video(1, 1);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(user, &channel, 30).await;
    int(app, &format!(r#"SELECT VideoID FROM "YouTubeVideos" WHERE PodcastID = {pod}"#)).await.unwrap() as i32
}

async fn playlist(app: &TestApp, user: &TestUser) -> i32 {
    let body = json!({
        "user_id": user.id, "name": "Mine", "include_unplayed": true, "include_partially_played": true, "include_played": false,
        "sort_order": "date_desc", "group_by_podcast": false, "icon_name": "ph-playlist",
    });
    app.post("/api/data/create_playlist").key(user).json(&body).send().await.ok_json()["playlist_id"].as_i64().unwrap() as i32
}

impl Listener {
    async fn send(&self, body: Value) -> crate::harness::http::TestResponse {
        self.app.post("/api/plugin/v1/next").bearer(&self.plugin.token).json(&body).send().await
    }

    async fn ask(&self, body: Value) -> Value {
        self.send(body).await.ok_json()
    }

    async fn queue(&self, items: &[(i32, bool)]) {
        for (id, is_youtube) in items {
            let body = json!({ "episode_id": id, "user_id": self.user.id, "is_youtube": is_youtube, "position": "bottom" });
            self.app.post("/api/data/queue_pod").key(&self.user).json(&body).send().await.assert_ok();
        }
    }

    async fn finish(&self, episode: i32) {
        let body = json!({ "updates": [{ "episode_id": episode, "position": 3600, "finished": true }] });
        self.app.post("/api/data/progress").key(&self.user).json(&body).send().await.assert_ok();
    }
}

/// The answer, without the anchor.
fn is(answer: &Value, episode: i32, source: &str) {
    assert_eq!((&answer["episode_id"], &answer["source"]), (&json!(episode), &json!(source)), "{answer}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_playlist_comes_first_then_the_podcast_then_the_queue() {
    let l = listener(4).await;
    let (a, b, c, d) = (l.eps[0], l.eps[1], l.eps[2], l.eps[3]);
    let list = playlist(&l.app, &l.user).await;
    // Newest first, so it's d c b a.
    let next = l.ask(json!({ "episode_id": d, "playlist_id": list })).await;
    assert_eq!(next, json!({ "episode_id": c, "is_youtube": false, "playlist_id": list, "source": "playlist", "anchor": null }));
    l.finish(d).await;
    is(&l.ask(json!({ "episode_id": d, "playlist_id": list })).await, c, "playlist");
    is(&l.ask(json!({ "episode_id": c, "playlist_id": list, "skip": true })).await, b, "playlist");

    // Its last one: nothing is left but what else there is.
    assert_eq!(l.ask(json!({ "episode_id": a, "playlist_id": list })).await, Value::Null);
    l.queue(&[(c, false)]).await;
    let next = l.ask(json!({ "episode_id": a, "playlist_id": list })).await;
    assert_eq!(next, json!({ "episode_id": c, "is_youtube": false, "playlist_id": null, "source": "queue", "anchor": null }));
    exec(&l.app, &format!(r#"UPDATE "Podcasts" SET AutoPlayNext = TRUE WHERE PodcastID = {}"#, l.pod)).await;
    let next = l.ask(json!({ "episode_id": a, "playlist_id": list })).await;
    assert_eq!((&next["playlist_id"], &next["episode_id"], &next["source"]), (&Value::Null, &json!(b), &json!("podcast")));
    // d is finished, so the podcast has nothing after c.
    assert_eq!(l.ask(json!({ "episode_id": c })).await, Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_queue_goes_on_from_the_top_or_after_a_skip_from_the_place() {
    let l = listener(4).await;
    let (a, b, c, d) = (l.eps[0], l.eps[1], l.eps[2], l.eps[3]);
    assert_eq!(l.ask(json!({ "episode_id": a })).await, Value::Null, "nothing is queued");
    assert_eq!(l.ask(json!({ "episode_id": a, "skip": true })).await, Value::Null);
    l.queue(&[(a, false), (b, false), (c, false), (d, false)]).await;

    is(&l.ask(json!({ "episode_id": c })).await, a, "queue");
    let next = l.ask(json!({ "episode_id": c, "skip": true })).await;
    is(&next, d, "queue");
    assert_eq!(next["anchor"], json!({ "episode_id": c, "is_youtube": false }));
    is(&l.ask(json!({ "episode_id": d, "skip": true })).await, a, "queue");

    // d ends: it leaves the queue, and the anchor says where it was.
    l.finish(d).await;
    is(&l.ask(json!({ "episode_id": d, "anchor": next["anchor"] })).await, a, "queue");
    // The same in the middle: from a to b, and b ends.
    let next = l.ask(json!({ "episode_id": a, "skip": true })).await;
    is(&next, b, "queue");
    l.finish(b).await;
    is(&l.ask(json!({ "episode_id": b, "anchor": next["anchor"] })).await, c, "queue");
    is(&l.ask(json!({ "episode_id": b })).await, a, "queue");

    // Not playing on by itself doesn't stop a skip.
    exec(&l.app, &format!(r#"UPDATE "UserSettings" SET AutoPlayQueue = FALSE WHERE UserID = {}"#, l.user.id)).await;
    assert_eq!(l.ask(json!({ "episode_id": a })).await, Value::Null);
    is(&l.ask(json!({ "episode_id": a, "skip": true })).await, c, "queue");
}

#[tokio::test(flavor = "multi_thread")]
async fn passed_over_and_completed_ones_do_not_come() {
    let l = listener(4).await;
    let (a, b, c, d) = (l.eps[0], l.eps[1], l.eps[2], l.eps[3]);
    l.queue(&[(a, false), (b, false), (c, false), (d, false)]).await;
    let passed = |ids: &[i32]| ids.iter().map(|id| json!({ "episode_id": id })).collect::<Vec<_>>();
    is(&l.ask(json!({ "episode_id": b, "passed_over": passed(&[a, b]) })).await, c, "queue");
    is(&l.ask(json!({ "episode_id": b, "skip": true, "passed_over": passed(&[a, c]) })).await, d, "queue");
    assert_eq!(l.ask(json!({ "episode_id": b, "passed_over": passed(&[a, c, d]) })).await, Value::Null);
    // Completed, but still in the queue.
    l.finish(c).await;
    l.queue(&[(c, false)]).await;
    is(&l.ask(json!({ "episode_id": d, "passed_over": passed(&[a]) })).await, b, "queue");
    assert_eq!(l.ask(json!({ "episode_id": d, "passed_over": passed(&[a, b]) })).await, Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn videos_are_told_from_episodes() {
    let l = listener(2).await;
    let video = video(&l.app, &l.user, "next").await;
    l.queue(&[(l.eps[0], false), (video, true), (l.eps[1], false)]).await;
    let next = l.ask(json!({ "episode_id": l.eps[0], "skip": true })).await;
    assert_eq!((&next["episode_id"], &next["is_youtube"]), (&json!(video), &json!(true)));
    let next = l.ask(json!({ "episode_id": video, "is_youtube": true, "skip": true })).await;
    is(&next, l.eps[1], "queue");
    assert_eq!(next["anchor"], json!({ "episode_id": video, "is_youtube": true }));
    let passed = json!([{ "episode_id": video, "is_youtube": true }]);
    is(&l.ask(json!({ "episode_id": l.eps[0], "passed_over": passed })).await, l.eps[1], "queue");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_belongs_to_someone_else_is_not_found_and_never_named() {
    let l = listener(2).await;
    let other = l.app.user("other").await;
    let (_, theirs) = show(&l.app, &other, 1).await;
    let their_list = playlist(&l.app, &other).await;
    let their_video = video(&l.app, &other, "theirs").await;
    let mine = l.eps[0];
    let gone = l.send(json!({ "episode_id": 2_000_000_000 })).await;
    gone.assert_status(404);
    for body in [
        json!({ "episode_id": theirs[0] }),
        json!({ "episode_id": their_video, "is_youtube": true }),
        json!({ "episode_id": -1 }),
        json!({ "episode_id": mine, "playlist_id": their_list }),
        json!({ "episode_id": mine, "playlist_id": 2_000_000_000 }),
        json!({ "episode_id": mine, "passed_over": [{ "episode_id": theirs[0] }] }),
        json!({ "episode_id": mine, "passed_over": [{ "episode_id": their_video, "is_youtube": true }] }),
    ] {
        let resp = l.send(body.clone()).await;
        assert_eq!((resp.status, resp.text()), (gone.status, gone.text()), "{body}");
    }

    // Someone else's anchor is one that isn't in the queue.
    l.queue(&[(mine, false), (l.eps[1], false)]).await;
    let next = l.ask(json!({ "episode_id": mine, "anchor": { "episode_id": theirs[0] } })).await;
    is(&next, l.eps[1], "queue");
    assert_eq!(next["anchor"], Value::Null);
    // Even if one got into the queue.
    for (episode, is_youtube) in [(their_video, true), (theirs[0], false)] {
        exec(&l.app, &format!(
            r#"INSERT INTO "EpisodeQueue" (EpisodeID, UserID, QueuePosition, is_youtube) VALUES ({episode}, {}, 0, {is_youtube})"#,
            l.user.id
        ))
        .await;
    }
    let next = l.ask(json!({ "episode_id": l.eps[1], "skip": true })).await;
    is(&next, mine, "queue");
    assert_eq!(next["anchor"], Value::Null, "{next}");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_plugin_with_the_scope_may_ask_and_not_too_much() {
    let l = listener(1).await;
    let body = json!({ "episode_id": l.eps[0] });
    l.app.post("/api/plugin/v1/next").json(&body).send().await.assert_status(401);
    l.app.post("/api/plugin/v1/next").key(&l.user).json(&body).send().await.assert_status(401);
    let without = l.app.plugin(&l.user, &[Scope::Devices, Scope::Playback, Scope::Progress]).await;
    l.app.post("/api/plugin/v1/next").bearer(&without.token).json(&body).send().await.assert_status(403);

    let passed = |n: usize| json!({ "episode_id": l.eps[0], "passed_over": vec![json!({ "episode_id": l.eps[0] }); n] });
    l.ask(passed(20)).await;
    l.send(passed(21)).await.assert_status(400);
    for _ in 0..58 {
        l.ask(body.clone()).await;
    }
    l.send(body).await.assert_status(429);
}

/// Every table's contents, as a checksum or as text.
async fn contents(app: &TestApp) -> BTreeMap<String, String> {
    let mut all = BTreeMap::new();
    match app.db() {
        DatabasePool::Postgres(pool) => {
            let tables: Vec<String> =
                sqlx::query_scalar("SELECT table_name::text FROM information_schema.tables WHERE table_schema = 'public'").fetch_all(pool).await.unwrap();
            for t in tables {
                let sql = format!(r#"SELECT COALESCE(string_agg(t::text, '|' ORDER BY t::text), '') FROM "{t}" t"#);
                all.insert(t, sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).fetch_one(pool).await.unwrap());
            }
        }
        DatabasePool::MySQL(pool) => {
            for row in sqlx::query("SHOW TABLES").fetch_all(pool).await.unwrap() {
                let t = crate::harness::env::col_string(&row, 0);
                let sum = sqlx::query(sqlx::AssertSqlSafe(format!("CHECKSUM TABLE `{t}`"))).fetch_one(pool).await.unwrap();
                all.insert(t, sum.get::<Option<i64>, _>(1).unwrap_or(0).to_string());
            }
        }
        DatabasePool::Sqlite(pool) => {
            let tables: Vec<String> = sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table'").fetch_all(pool).await.unwrap();
            for t in tables {
                let columns: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT name FROM pragma_table_info('{t}')"))).fetch_all(pool).await.unwrap();
                let row = columns.iter().map(|c| format!(r#"quote("{c}")"#)).collect::<Vec<_>>().join(" || ',' || ");
                let sql = format!(r#"SELECT COALESCE(group_concat(r, '|'), '') FROM (SELECT {row} AS r FROM "{t}")"#);
                all.insert(t, sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).fetch_one(pool).await.unwrap());
            }
        }
    }
    all
}

#[tokio::test(flavor = "multi_thread")]
async fn asking_changes_nothing() {
    let l = listener(3).await;
    let list = playlist(&l.app, &l.user).await;
    l.queue(&l.eps.iter().map(|e| (*e, false)).collect::<Vec<_>>()).await;
    // The first one notes that the plugin was seen.
    l.ask(json!({ "episode_id": l.eps[0] })).await;
    let before = contents(&l.app).await;
    assert!(before.len() > 50, "{}", before.len());
    for skip in [false, true] {
        is(&l.ask(json!({ "episode_id": l.eps[0], "skip": skip })).await, l.eps[1], "queue");
        is(&l.ask(json!({ "episode_id": l.eps[2], "playlist_id": list, "skip": skip })).await, l.eps[1], "playlist");
        l.ask(json!({ "episode_id": l.eps[1], "skip": skip, "passed_over": [{ "episode_id": l.eps[2] }] })).await;
    }
    let after = contents(&l.app).await;
    for (table, was) in &before {
        assert_eq!(after.get(table), Some(was), "{table}");
    }
}
