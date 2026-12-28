//! The per-episode actions on YouTube videos, which have tables and queries of their own.

use crate::harness::*;

struct Watcher {
    user: TestUser,
    pod: i32,
    /// The channel's three videos, by id.
    videos: Vec<i32>,
}

async fn watcher(app: &TestApp, name: &str) -> Watcher {
    let user = app.user(name).await;
    let channel = app.youtube_channel("actions").video(1, 3).video(2, 2).video(3, 1);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    let mut videos = Vec::new();
    for n in 1..=3 {
        let sql = format!(r#"SELECT VideoID FROM "YouTubeVideos" WHERE PodcastID = {pod} AND YouTubeVideoID = '{}'"#, channel.video_id(n));
        videos.push(int(app, &sql).await.unwrap() as i32);
    }
    videos.sort();
    Watcher { user, pod, videos }
}

impl Watcher {
    async fn post(&self, app: &TestApp, path: &str, mut body: Value) -> Value {
        body["user_id"] = json!(self.user.id);
        body["is_youtube"] = json!(true);
        app.post(&format!("/api/data/{path}")).key(&self.user).json(&body).send().await.ok_json()
    }

    /// `path` for one video.
    async fn act(&self, app: &TestApp, path: &str, video: i32) {
        self.post(app, path, json!({ "episode_id": video })).await;
    }

    async fn bulk(&self, app: &TestApp, path: &str, videos: &[i32]) -> i64 {
        let done = self.post(app, path, json!({ "episode_ids": videos })).await;
        assert!(done["failed_count"].is_null(), "{path}: {done}");
        done["processed_count"].as_i64().unwrap()
    }

    async fn get(&self, app: &TestApp, path: &str) -> Value {
        app.get(&format!("/api/data/{path}")).key(&self.user).send().await.ok_json()
    }

    async fn saved(&self, app: &TestApp) -> Vec<i32> {
        ids(&self.get(app, &format!("saved_episode_list/{}", self.user.id)).await["saved_episodes"])
    }

    async fn saved_stat(&self, app: &TestApp) -> Value {
        self.get(app, &format!("get_stats?user_id={}", self.user.id)).await["EpisodesSaved"].clone()
    }

    /// Videos of the channel with `flag` set.
    async fn flagged(&self, app: &TestApp, flag: &str) -> Vec<i32> {
        let list = app.episodes(&self.user, self.pod).await;
        let set: Vec<Value> = list.into_iter().filter(|v| v[flag] == true).collect();
        ids(&json!(set))
    }

    async fn metadata(&self, app: &TestApp, video: i32) -> Value {
        self.post(app, "get_episode_metadata", json!({ "episode_id": video })).await["episode"].clone()
    }

    async fn history(&self, app: &TestApp) -> Vec<Value> {
        self.get(app, &format!("user_history/{}", self.user.id)).await["data"].as_array().unwrap().clone()
    }

    async fn queued(&self, app: &TestApp) -> Vec<i32> {
        let body = self.get(app, &format!("get_queued_episodes?user_id={}", self.user.id)).await;
        body["data"].as_array().unwrap().iter().map(|v| v["episodeid"].as_i64().unwrap() as i32).collect()
    }
}

/// Video ids in a listing, sorted; every row must be marked as a video.
fn ids(list: &Value) -> Vec<i32> {
    let mut ids: Vec<i32> = list
        .as_array()
        .unwrap_or_else(|| panic!("not a list: {list}"))
        .iter()
        .map(|v| {
            assert_eq!(v["is_youtube"], true, "{v}");
            v["episodeid"].as_i64().or(v["Episodeid"].as_i64()).unwrap() as i32
        })
        .collect();
    ids.sort();
    ids
}

#[tokio::test(flavor = "multi_thread")]
async fn saving_and_unsaving_a_video() {
    let app = TestApp::new().await;
    let w = watcher(&app, "saver").await;
    let other = watcher(&app, "other").await;
    let (first, second) = (w.videos[0], w.videos[1]);

    w.act(&app, "save_episode", first).await;
    w.act(&app, "save_episode", second).await;
    w.act(&app, "save_episode", second).await;
    assert_eq!(w.saved(&app).await, [first, second], "saving twice keeps one");
    assert_eq!(w.flagged(&app, "saved").await, [first, second]);
    assert_eq!(w.metadata(&app, first).await["is_saved"], true);
    assert_eq!(w.saved_stat(&app).await, 2);

    // Someone else on the same channel has their own copy.
    assert_eq!(other.saved(&app).await, [0; 0]);
    assert_eq!(other.saved_stat(&app).await, 0);
    other.act(&app, "save_episode", other.videos[0]).await;
    let theirs = json!({ "episode_id": first, "user_id": other.user.id, "is_youtube": true });
    app.post("/api/data/save_episode").key(&other.user).json(&theirs).send().await.assert_status(404);
    app.post("/api/data/remove_saved_episode").key(&other.user).json(&theirs).send().await;
    assert_eq!(w.saved(&app).await, [first, second]);
    assert_eq!(other.saved(&app).await, [other.videos[0]]);

    w.act(&app, "remove_saved_episode", first).await;
    w.act(&app, "remove_saved_episode", first).await;
    assert_eq!(w.saved(&app).await, [second]);
    assert_eq!(w.flagged(&app, "saved").await, [second]);
    assert_eq!(w.metadata(&app, first).await["is_saved"], false);
    assert_eq!(w.saved_stat(&app).await, 1);
    let tally = int(&app, &format!(r#"SELECT EpisodesSaved FROM "UserStats" WHERE UserID = {}"#, w.user.id)).await;
    assert_eq!(tally, Some(1), "repeats aren't counted");
    assert_eq!(other.saved(&app).await, [other.videos[0]]);
    assert_eq!(other.saved_stat(&app).await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn saving_videos_in_bulk() {
    let app = TestApp::new().await;
    let w = watcher(&app, "bulk").await;
    let other = watcher(&app, "other").await;

    w.act(&app, "save_episode", w.videos[0]).await;
    assert_eq!(w.bulk(&app, "bulk_save_episodes", &w.videos).await, 2, "one was saved already");
    assert_eq!(w.saved(&app).await, w.videos);
    assert_eq!(w.saved_stat(&app).await, 3);
    assert_eq!(other.saved(&app).await, [0; 0]);

    for video in &w.videos {
        w.act(&app, "remove_saved_episode", *video).await;
    }
    assert_eq!(w.saved(&app).await, [0; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn videos_in_collections() {
    let app = TestApp::new().await;
    let w = watcher(&app, "collector").await;
    let video = w.videos[0];
    let created = w.post(&app, "collections/create", json!({ "name": "Watch later" })).await;
    let own = created["collection_id"].as_i64().unwrap();
    let list = w.get(&app, &format!("collections/user/{}", w.user.id)).await;
    let default = list["collections"].as_array().unwrap().iter().find(|c| c["is_default"] == true).unwrap()["collection_id"].as_i64().unwrap();

    // The default collection is the saved list.
    for collection in [own, default] {
        let path = format!("collections/{collection}/episodes?limit=50&offset=0&sort_by=date&sort_order=desc&filter=all");
        w.act(&app, &format!("collections/{collection}/add_episode"), video).await;
        assert_eq!(ids(&w.get(&app, &path).await["saved_episodes"]), [video]);
        let member = w.get(&app, &format!("episode_collections/{}/{video}?is_youtube=true", w.user.id)).await;
        assert!(member["collection_ids"].as_array().unwrap().contains(&json!(collection)), "{member}");
        w.act(&app, &format!("collections/{collection}/remove_episode"), video).await;
        assert_eq!(ids(&w.get(&app, &path).await["saved_episodes"]), [0; 0]);

        let all: Vec<Value> = w.videos.iter().map(|v| json!([v, true])).collect();
        w.post(&app, "collections/bulk_add", json!({ "collection_id": collection, "episodes": all })).await;
        assert_eq!(ids(&w.get(&app, &path).await["saved_episodes"]), w.videos);
    }
    assert_eq!(w.saved(&app).await, w.videos);
}

#[tokio::test(flavor = "multi_thread")]
async fn queueing_videos() {
    let app = TestApp::new().await;
    let w = watcher(&app, "queuer").await;
    let [a, b, c] = w.videos[..] else { panic!("three videos") };

    w.post(&app, "queue_pod", json!({ "episode_id": a, "position": "bottom" })).await;
    assert_eq!(w.bulk(&app, "bulk_queue_episodes", &[b, c]).await, 2);
    assert_eq!(w.flagged(&app, "queued").await, w.videos);
    w.act(&app, "queue_bump", c).await;
    assert_eq!(w.queued(&app).await[0], c);
    let order: Vec<Value> = [b, a, c].iter().map(|v| json!({ "episode_id": v, "is_youtube": true })).collect();
    w.post(&app, &format!("reorder_queue?user_id={}", w.user.id), json!({ "episodes": order })).await;
    assert_eq!(w.queued(&app).await, [b, a, c]);
    w.act(&app, "remove_queued_pod", a).await;
    assert_eq!(w.queued(&app).await, [b, c]);
}

#[tokio::test(flavor = "multi_thread")]
async fn playing_and_completing_videos() {
    let app = TestApp::new().await;
    let w = watcher(&app, "player").await;
    let other = watcher(&app, "other").await;
    let [a, b, c] = w.videos[..] else { panic!("three videos") };

    w.post(&app, "record_podcast_history", json!({ "episode_id": a, "episode_pos": 5.0 })).await;
    w.post(&app, "record_listen_duration", json!({ "episode_id": a, "listen_duration": 42.0 })).await;
    let at = chrono::Utc::now().timestamp_millis();
    let update = json!({ "episode_id": b, "is_youtube": true, "position": 77.0, "listened": 10.0, "at": at });
    w.post(&app, "progress", json!({ "sent_at": at, "client": "web", "updates": [update] })).await;
    let history = w.history(&app).await;
    assert_eq!(ids(&json!(history)), [a, b]);
    let position = |id: i32| history.iter().find(|v| v["episodeid"] == id).unwrap()["listenduration"].clone();
    assert_eq!((position(a), position(b)), (json!(42), json!(77)));
    assert!(other.history(&app).await.is_empty());

    w.act(&app, "mark_episode_completed", a).await;
    assert_eq!(w.bulk(&app, "bulk_mark_episodes_completed", &[b, c]).await, 2);
    assert_eq!(w.flagged(&app, "Completed").await, w.videos);
    w.act(&app, "mark_episode_uncompleted", a).await;
    assert_eq!(w.bulk(&app, "bulk_mark_episodes_uncompleted", &[b]).await, 1);
    assert_eq!(w.flagged(&app, "Completed").await, [c]);
    assert_eq!(other.flagged(&app, "Completed").await, [0; 0]);

    w.post(&app, "update_episode_duration", json!({ "episode_id": a, "new_duration": 700 })).await;
    assert_eq!(w.metadata(&app, a).await["episodeduration"], 700);
}

#[tokio::test(flavor = "multi_thread")]
async fn downloaded_hidden_dismissed_and_labelled_videos() {
    let app = TestApp::new().await;
    let w = watcher(&app, "keeper").await;
    let [a, b, _] = w.videos[..] else { panic!("three videos") };
    let u = w.user.id;

    for video in [a, b] {
        exec(&app, &format!(
            r#"INSERT INTO "DownloadedVideos" (UserID, VideoID, DownloadedSize, DownloadedLocation) VALUES ({u}, {video}, 1, '/tmp/none-{video}.mp3')"#
        )).await;
    }
    w.act(&app, "save_episode", a).await;
    let downloads = w.get(&app, &format!("download_episode_list?user_id={u}")).await["downloaded_episodes"].clone();
    assert_eq!(ids(&downloads), [a, b]);
    let saved: Vec<Value> = downloads.as_array().unwrap().iter().filter(|v| v["saved"] == true).cloned().collect();
    assert_eq!(ids(&json!(saved)), [a]);
    assert_eq!(w.flagged(&app, "downloaded").await, [a, b]);
    w.act(&app, "delete_episode", a).await;
    assert_eq!(w.bulk(&app, "bulk_delete_downloaded_episodes", &[b]).await, 1);
    assert_eq!(w.flagged(&app, "downloaded").await, [0; 0]);

    let one = json!({ "episodes": [{ "episode_id": a, "is_youtube": true }] });
    for path in ["episodes/hide", "episodes/unhide", "inbox/dismiss", "inbox/restore"] {
        w.post(&app, path, one.clone()).await;
        let count = |sql: &str| format!(r#"SELECT COUNT(*) FROM {sql} AND VideoID = {a}"#);
        let hidden = int(&app, &count(r#""YouTubeVideos" WHERE Hidden = TRUE"#)).await;
        assert_eq!(hidden, Some(i64::from(path == "episodes/hide")), "{path}");
    }
    let label = w.post(&app, "labels", json!({ "name": "Later" })).await["label_id"].as_i64().unwrap();
    let body = json!({ "episodes": one["episodes"], "assigned": true });
    w.post(&app, &format!("labels/{label}/episodes"), body).await;
    let assigned = w.get(&app, "labels/assignments").await;
    assert_eq!(assigned.as_array().unwrap().len(), 1, "{assigned}");
}
