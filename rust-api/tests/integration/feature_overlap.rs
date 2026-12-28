//! Where separate features act on the same episodes: the queue, automatic downloads and their
//! limits, hidden and bulk-completed episodes, and SponsorBlock.

use pinepods_api::services::sponsorblock::run_due;

use pinepods_api::services::media::MediaRef;

use crate::ad_detection_llm::{feed, podcast, remote_backends, save, start_llm_mock, transcript, wait_for_transcript};
use crate::harness::files::data_dir;
use crate::harness::*;

struct Library {
    app: TestApp,
    user: TestUser,
    pod: i32,
    /// Episode ids, oldest first.
    eps: Vec<i32>,
}

async fn library(n: u32) -> Library {
    let app = TestApp::new().await;
    let user = app.user("mixer").await;
    let pod = app.subscribe(&user, &app.feed("show.xml", &Feed::with_episodes("Show", n)), n as usize).await;
    let mut eps = Vec::new();
    for i in 1..=n {
        eps.push(app.episode_id(&user, pod, &format!("Episode {i}")).await);
    }
    Library { app, user, pod, eps }
}

impl Library {
    async fn post(&self, path: &str, mut body: Value) -> Value {
        body["user_id"] = json!(self.user.id);
        let resp = self.app.post(&format!("/api/data/{path}")).key(&self.user).json(&body).send().await;
        resp.assert_ok();
        resp.ok_json()
    }

    async fn queue(&self, episode: i32, is_youtube: bool) {
        self.post("queue_pod", json!({ "episode_id": episode, "is_youtube": is_youtube, "position": "bottom" })).await;
    }

    async fn queued(&self) -> Vec<i32> {
        let body = self.app.get("/api/data/get_queued_episodes").key(&self.user).query("user_id", self.user.id).send().await.ok_json();
        body["data"].as_array().unwrap().iter().map(|e| e["episodeid"].as_i64().unwrap() as i32).collect()
    }

    async fn hide(&self, episode: i32) {
        self.post("episodes/hide", json!({ "episodes": [{ "episode_id": episode, "is_youtube": false }] })).await;
    }

    /// A finished download from `date`, with a real file.
    async fn download(&self, episode: i32, date: &str, auto: bool) {
        let dir = data_dir().join("downloads").join(&self.app.tag);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{}_{episode}.mp3", self.user.id));
        std::fs::write(&path, b"audio").unwrap();
        exec(&self.app, &format!(
            r#"INSERT INTO "DownloadedEpisodes" (UserID, EpisodeID, DownloadedDate, DownloadedSize, DownloadedLocation, AutoDownloaded)
               VALUES ({}, {episode}, '{date}', 5, '{}', {})"#,
            self.user.id,
            path.display(),
            if auto { "TRUE" } else { "FALSE" },
        ))
        .await;
    }

    /// The episodes (1-based numbers) still downloaded.
    async fn downloaded(&self) -> Vec<usize> {
        let mut found = Vec::new();
        for (i, episode) in self.eps.iter().enumerate() {
            let sql = format!(r#"SELECT COUNT(*) FROM "DownloadedEpisodes" WHERE UserID = {} AND EpisodeID = {episode}"#, self.user.id);
            if int(&self.app, &sql).await != Some(0) {
                found.push(i + 1);
            }
        }
        found
    }

    async fn prune(&self) {
        self.app.db().prune_auto_downloads(None).await.unwrap();
    }
}

const LONG_AGO: &str = "2026-01-01 10:00:00";

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_automatic_download_stays_until_it_leaves_the_queue() {
    let l = library(6).await;
    for &episode in &l.eps {
        l.download(episode, LONG_AGO, true).await;
    }
    for n in [0, 1, 2] {
        l.queue(l.eps[n], false).await;
    }
    l.post("user/set_keep_latest_downloads", json!({ "count": 1 })).await;
    l.prune().await;
    assert_eq!(l.downloaded().await, [1, 2, 3, 6]);

    // Sorting rewrites the queue without letting go of its downloads.
    l.post("sort_queue", json!({ "order": "shuffle" })).await;
    l.prune().await;
    assert_eq!(l.downloaded().await, [1, 2, 3, 6]);

    // Hiding or completing an episode takes it out of the queue, and its download with it.
    l.hide(l.eps[0]).await;
    l.post("bulk_mark_episodes_completed", json!({ "episode_ids": [l.eps[1]], "is_youtube": false })).await;
    assert_eq!(l.queued().await, [l.eps[2]]);
    l.prune().await;
    assert_eq!(l.downloaded().await, [3, 6]);
}

#[tokio::test(flavor = "multi_thread")]
async fn sorting_the_queue_leaves_hidden_episodes_out() {
    let l = library(4).await;
    for &episode in l.eps.iter().rev() {
        l.queue(episode, false).await;
    }
    l.hide(l.eps[1]).await;
    l.post("sort_queue", json!({ "order": "date_asc" })).await;
    assert_eq!(l.queued().await, [l.eps[0], l.eps[2], l.eps[3]]);
}

#[tokio::test(flavor = "multi_thread")]
async fn bulk_completion_and_deleting_finished_downloads() {
    let l = library(5).await;
    for &episode in &l.eps[..4] {
        l.download(episode, LONG_AGO, false).await;
    }
    l.hide(l.eps[3]).await;
    let done = l.post(&format!("podcast/{}/complete", l.pod), json!({})).await;
    assert_eq!(done["changed"], 4, "all but the hidden one");

    let age = |hours: i64| {
        let at = (chrono::Utc::now() - chrono::Duration::hours(hours)).format("%Y-%m-%d %H:%M:%S");
        format!(r#"UPDATE "UserEpisodeState" SET CompletedAt = '{at}' WHERE UserID = {} AND Completed = TRUE"#, l.user.id)
    };
    exec(&l.app, &age(2)).await;
    l.app.db().auto_delete_finished_downloads().await.unwrap();
    assert_eq!(l.downloaded().await, [1, 2, 3, 4], "only with \"delete when finished\" on");

    exec(&l.app, &format!(r#"UPDATE "Users" SET AutoDeleteOnComplete = TRUE WHERE UserID = {}"#, l.user.id)).await;
    exec(&l.app, &age(0)).await;
    l.app.db().auto_delete_finished_downloads().await.unwrap();
    assert_eq!(l.downloaded().await, [1, 2, 3, 4], "an hour to undo it");
    exec(&l.app, &age(2)).await;
    l.app.db().auto_delete_finished_downloads().await.unwrap();
    assert_eq!(l.downloaded().await, [4], "completed in bulk counts as finished; hidden doesn't");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_video_whose_last_seconds_are_skipped_finishes_and_leaves_the_queue_waiting() {
    let l = library(1).await;
    let (app, user) = (&l.app, &l.user);
    let channel = app.youtube_channel("overlap").video(1, 0);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(user, &channel, 30).await;
    let video = int(app, &format!(r#"SELECT VideoID FROM "YouTubeVideos" WHERE PodcastID = {pod}"#)).await.unwrap() as i32;
    let yt = channel.video_id(1);
    let hash = pinepods_api::services::http::content_hash(&yt);
    let segments = json!([{ "videoID": yt, "hash": hash, "segments": [
        { "category": "sponsor", "actionType": "skip", "segment": [560.0, 601.0], "UUID": "x", "videoDuration": 601.0, "locked": 0, "votes": 1 }
    ] }]);
    app.fixtures().serve(&format!("sponsorblock/api/skipSegments/{}", &hash[..4]), Fixture::new("application/json", segments.to_string()));
    l.post("update_sponsorblock_settings", json!({ "enabled": true })).await;
    run_due(&app.state.db_pool, &app.state.config).await.unwrap();

    app.put("/api/data/update_auto_play_queue").key(user).json(&json!({ "user_id": user.id, "enabled": false })).send().await.assert_ok();
    l.queue(video, true).await;
    l.queue(l.eps[0], false).await;

    let skips = app.get("/api/data/episode_skip_segments").key(user)
        .query("episode_id", video).query("user_id", user.id).query("is_youtube", true).send().await.ok_json();
    assert_eq!(skips["segments"][0]["end_time"], 601.0, "{skips}");
    let now = chrono::Utc::now().timestamp_millis();
    app.post("/api/data/progress").key(user)
        .json(&json!({ "sent_at": now, "client": "web", "updates": [
            { "episode_id": video, "is_youtube": true, "position": 601.0, "listened": 30.0, "ads_skipped": 41.0, "finished": true, "at": now }
        ] }))
        .send().await.assert_ok();

    assert_eq!(int(app, &format!(r#"SELECT CASE WHEN Completed THEN 1 ELSE 0 END FROM "YouTubeVideos" WHERE VideoID = {video}"#)).await, Some(1));
    assert_eq!(l.queued().await, [l.eps[0]]);
    let on = app.get(&format!("/api/data/get_auto_play_queue/{}", user.id)).key(user).send().await.ok_json();
    assert_eq!(on["enabled"], false);
}

/// A show whose new episodes are transcribed, by a remote service.
async fn transcribed_show(settings: &str) -> (TestApp, TestUser, i32) {
    let app = TestApp::new().await;
    let (url, _) = start_llm_mock().await;
    save(&app, remote_backends(&url)).await;
    let user = app.user("reader").await;
    let pod = podcast(&app, &user).await;
    exec(&app, &format!(r#"UPDATE "Podcasts" SET AutoTranscribe = TRUE, {settings} WHERE PodcastID = {pod}"#)).await;
    (app, user, pod)
}

async fn count(app: &TestApp, table: &str) -> i64 {
    int(app, &format!(r#"SELECT COUNT(*) FROM "{table}""#)).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_episode_keep_latest_leaves_out_is_transcribed_without_a_download() {
    for settings in ["AutoQueue = TRUE, AutoQueuedOnly = TRUE", "AutoQueuedOnly = FALSE"] {
        let (app, user, pod) = transcribed_show(&format!("AutoDownload = TRUE, KeepLatestDownloads = 1, {settings}")).await;
        // Two at once: only the newer one is downloaded.
        app.feed("ads.xml", &feed(&app, 3));
        app.refresh().await;
        let (older, newer) = (app.episode_id(&user, pod, "Episode 2").await, app.episode_id(&user, pod, "Episode 3").await);
        wait_for_transcript(&app, &user, MediaRef::Episode(older)).await;
        wait_for_transcript(&app, &user, MediaRef::Episode(newer)).await;
        eventually("the newer one downloaded", || async { (count(&app, "DownloadedEpisodes").await == 1).then_some(()) }).await;
        let source = |episode: i32| {
            let sql = format!(r#"SELECT AudioSource FROM "EpisodeTranscripts" WHERE EpisodeID = {episode}"#);
            let app = &app;
            async move { text(app, &sql).await }
        };
        assert_ne!(source(older).await.as_deref(), Some("download"), "{settings}");
        assert_eq!(source(newer).await.as_deref(), Some("download"), "{settings}: from the copy that is played");
        assert_eq!(count(&app, "EpisodeTranscripts").await, 2, "{settings}");
        assert_eq!(app.fixtures().hits("audio/ads3.wav").len(), 1, "{settings}: fetched once");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_first_import_is_not_queued_downloaded_or_transcribed() {
    let (app, user, _) = transcribed_show("AutoQueuedOnly = FALSE").await;
    let audio = app.fixtures().serve("audio/old.wav", Fixture::new("audio/wav", files::wav_with_gap(10, 5)));
    let url = app.feed("cut.xml", &Feed::new("Cut Short").episode(Episode::new(1).enclosure(&audio)));
    exec(&app, &format!(
        r#"INSERT INTO "Podcasts" (PodcastName, FeedURL, UserID, AutoDownload, AutoQueue, AutoTranscribe)
           VALUES ('Cut Short', '{url}', {}, TRUE, TRUE, TRUE)"#,
        user.id
    ))
    .await;
    let pod = int(&app, r#"SELECT MAX(PodcastID) FROM "Podcasts""#).await.unwrap() as i32;
    app.db().link_feed(pod).await.unwrap();
    app.refresh().await;
    assert_eq!(app.episodes(&user, pod).await.len(), 1);
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    for table in ["EpisodeQueue", "DownloadedEpisodes", "EpisodeTranscripts"] {
        assert_eq!(count(&app, table).await, 0, "{table}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn queueing_after_hiding_bulk_completion_or_sorting_processes_an_episode_once() {
    let (app, user, pod) = transcribed_show("AutoQueuedOnly = TRUE").await;
    let one = app.episode_id(&user, pod, "Episode 1").await;
    let l = Library { app, user, pod, eps: vec![one] };
    l.queue(one, false).await;
    wait_for_transcript(&l.app, &l.user, MediaRef::Episode(one)).await;
    let made = || async { int(&l.app, r#"SELECT TranscriptID FROM "EpisodeTranscripts""#).await };
    let first = made().await;

    l.hide(one).await;
    assert!(l.queued().await.is_empty());
    l.queue(one, false).await;
    l.app.post(&format!("/api/data/podcast/{}/complete", l.pod)).key(&l.user).json(&json!({})).send().await.assert_ok();
    l.queue(one, false).await;
    l.app.post("/api/data/reorder_queue").key(&l.user).query("user_id", l.user.id)
        .json(&json!({ "episodes": [{ "episode_id": one, "is_youtube": false }] })).send().await.assert_ok();
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    assert_eq!(made().await, first);
    assert_eq!(count(&l.app, "EpisodeTranscripts").await, 1);
    assert_eq!(transcript(&l.app, &l.user, MediaRef::Episode(one)).await["status"], "complete");
}

/// Two or three episodes each of shows A, B and C, in a playlist that takes turns.
#[tokio::test(flavor = "multi_thread")]
async fn turns_leave_out_hidden_episodes_and_podcasts_out_of_the_feed() {
    let app = TestApp::new().await;
    let user = app.user("mixer").await;
    let mut pods = Vec::new();
    let mut age = 40;
    for name in ["A", "B", "C"] {
        let mut show = Feed::new(&format!("Show {name}"));
        for n in 1..=3 {
            age -= 1;
            let at = chrono::Utc::now() - chrono::Duration::days(age);
            show = show.episode(Episode::new(n).title(&format!("{name}{n}")).pub_date(at).duration(Some(1000)));
        }
        pods.push(app.subscribe(&user, &app.feed(&format!("{name}.xml"), &show), 3).await);
    }
    let l = Library { app, user, pod: pods[0], eps: Vec::new() };
    let id = |title: &str| {
        let (pod, title) = (pods[(title.as_bytes()[0] - b'A') as usize], title.to_string());
        let l = &l;
        async move { l.app.episode_id(&l.user, pod, &title).await }
    };
    let playlist = l.post("create_playlist", json!({
        "name": "Turns", "include_unplayed": true, "include_partially_played": true, "include_played": false,
        "sort_order": "date_asc", "group_by_podcast": false, "icon_name": "ph-playlist", "podcast_order": "alternate",
    })).await["playlist_id"].as_i64().unwrap();
    // Heard: B1 to the end, then some of A1 and C1, then C2 to the end.
    for (title, position, ago) in [("B1", 1000.0, 400), ("A1", 300.0, 300), ("C1", 300.0, 200), ("C2", 1000.0, 100)] {
        let at = 1_000_000_000_000i64;
        l.post("progress", json!({ "sent_at": at, "updates": [{
            "episode_id": id(title).await, "position": position, "at": at - ago * 1000, "finished": position >= 1000.0,
        }] })).await;
    }
    l.hide(id("A1").await).await;
    l.app.put(&format!("/api/data/podcast/{}/feed", pods[2])).key(&l.user).json(&json!({ "feed": false })).send().await.assert_ok();

    // A's turn comes first: hiding A1 wasn't hearing it. C, heard last, only has what was started.
    let expected = ["A2", "B2", "C1", "A3", "B3"];
    let titles = |list: &Value, key: &str| -> Vec<String> {
        list.as_array().unwrap().iter().map(|e| e[key].as_str().unwrap().to_string()).collect()
    };
    let shown = l.app.get("/api/data/get_playlist_episodes").key(&l.user)
        .query("user_id", l.user.id).query("playlist_id", playlist).send().await.ok_json();
    assert_eq!(titles(&shown["episodes"], "episodetitle"), expected);
    assert_eq!((shown["total"].as_i64(), shown["stats"]["podcast_count"].as_i64()), (Some(5), Some(3)));

    // The list of playlists agrees, also straight after another episode is hidden.
    let listed = || async {
        let all = l.app.get("/api/data/get_playlists").key(&l.user).query("user_id", l.user.id).send().await.ok_json();
        let mine = all["playlists"].as_array().unwrap().iter().find(|p| p["playlist_id"] == playlist).unwrap().clone();
        (mine["episode_count"].as_i64().unwrap(), titles(&mine["preview_episodes"], "title"))
    };
    l.app.db().update_playlist_contents(playlist as i32).await.unwrap();
    assert_eq!(listed().await, (5, expected[..3].iter().map(|t| t.to_string()).collect()));
    l.hide(id("A2").await).await;
    assert_eq!(listed().await, (4, vec!["B2".to_string(), "C1".to_string(), "A3".to_string()]));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_december_columns_are_added_to_an_older_database() {
    let l = library(2).await;
    let columns = [
        ("UserSettings", "AutoPlayQueue"),
        ("Users", "KeepLatestDownloads"),
        ("Podcasts", "KeepLatestDownloads"),
        ("DownloadedEpisodes", "AutoDownloaded"),
        ("UserSettings", "AutoDownloadNewPodcasts"),
        ("UserSettings", "NotifyNewPodcasts"),
        ("UserSettings", "AutoPlayNextNewPodcasts"),
        ("UserSettings", "TrimSilenceNewPodcasts"),
        ("UserSettings", "SponsorBlockEnabled"),
        ("UserSettings", "SponsorBlockCategories"),
        ("YouTubeVideos", "SponsorBlockCheckedAt"),
        ("YouTubeVideos", "SponsorBlockNextCheck"),
        ("Podcasts", "VideoExcludeShorts"),
        ("YouTubeVideos", "IsShort"),
        ("UserEpisodeState", "Hidden"),
        ("YouTubeVideos", "Hidden"),
        ("Podcasts", "FeedEnabled"),
        ("UserSettings", "ThemeMatchSystem"),
        ("UserSettings", "LightTheme"),
        ("UserSettings", "DarkTheme"),
        ("Episodes", "InlineChapters"),
        ("Podcasts", "AutoQueuedOnly"),
        ("AISettings", "AutoQueuedOnly"),
        ("Podcasts", "PodcastPriority"),
        ("Playlists", "PodcastOrder"),
        ("Episodes", "EditedMetadata"),
        ("Podcasts", "AudioOnly"),
        ("Episodes", "EpisodeLink"),
        ("UserSettings", "RecapMode"),
        ("UserSettings", "RecapAfterDays"),
        ("UserSettings", "Navigation"),
    ];
    for (table, column) in columns {
        exec(&l.app, &format!(r#"ALTER TABLE "{table}" DROP COLUMN {column}"#)).await;
    }
    let versions = ["130", "132", "133", "135", "136", "137", "138", "140", "141", "142", "143", "144", "145", "148", "149", "151", "152", "153", "163", "169"];
    exec(&l.app, r#"DROP TABLE "ListeningNotes""#).await;
    exec(&l.app, r#"DROP TABLE "YouTubeWaitingVideos""#).await;
    rerun_migrations(&l.app, &versions).await;
    for (table, column) in columns {
        assert_eq!(int(&l.app, &format!(r#"SELECT COUNT({column}) FROM "{table}" WHERE 1 = 0"#)).await, Some(0), "{table}.{column}");
    }

    assert_eq!(int(&l.app, r#"SELECT COUNT(ShareKey) + COUNT(ShareExpires) + COUNT(ClipTitle) FROM "ListeningNotes""#).await, Some(0));
    assert_eq!(int(&l.app, r#"SELECT COUNT(*) FROM "YouTubeWaitingVideos""#).await, Some(0));

    // The settings work, and running them again keeps what was chosen.
    l.post("user/set_keep_latest_downloads", json!({ "count": 3 })).await;
    l.hide(l.eps[0]).await;
    rerun_migrations(&l.app, &versions).await;
    assert_eq!(l.post("get_keep_latest_downloads", json!({})).await["count"], 3);
    let feed = l.app.get(&format!("/api/data/return_episodes/{}", l.user.id)).key(&l.user).send().await.ok_json();
    assert_eq!(feed["episodes"].as_array().unwrap().len(), 1, "still hidden, and the podcast is in the feed by default");
}

#[tokio::test(flavor = "multi_thread")]
async fn single_episodes_work_with_the_other_features() {
    let l = library(1).await;
    let mut ids = Vec::new();
    for n in 1..=3 {
        let url = l.app.fixtures().url(&format!("single{n}.mp3"));
        ids.push(l.post("add_single_episode", json!({ "audio_url": url, "title": format!("Single {n}") })).await);
    }
    let pod = ids[0]["podcast_id"].as_i64().unwrap();
    let eps: Vec<i32> = ids.iter().map(|i| i["episode_id"].as_i64().unwrap() as i32).collect();

    // It isn't a subscription: nothing in the inbox or the feed, and nothing is refreshed.
    let inbox = l.app.get("/api/data/inbox").key(&l.user).query("user_id", l.user.id).send().await.ok_json();
    assert!(!inbox.to_string().contains("Single "), "{inbox}");
    let feed = l.app.get(&format!("/api/data/return_episodes/{}", l.user.id)).key(&l.user).send().await.ok_json();
    assert!(!feed.to_string().contains("Single "), "{feed}");
    l.app.refresh().await;
    for path in [format!("/api/data/podcast/{pod}/refresh"), "/api/data/refresh_podcast_details".to_string()] {
        let answer = l.app.post(&path).key(&l.user).json(&json!({ "podcast_id": pod, "user_id": l.user.id })).send().await;
        assert_eq!(answer.status.as_u16(), 404, "{path}");
    }
    let failures = format!(r#"SELECT COALESCE(ConsecutiveFailures, 0) FROM "Podcasts" WHERE PodcastID = {pod}"#);
    assert_eq!(int(&l.app, &failures).await, Some(0));

    // The podcast's options apply to it like to any other.
    l.post("set_podcast_priority", json!({ "podcast_id": pod, "priority": 1 })).await;
    l.post("podcast/set_keep_latest_downloads", json!({ "podcast_id": pod, "count": 1 })).await;
    l.download(eps[0], LONG_AGO, false).await;
    l.prune().await;
    let kept = format!(r#"SELECT COUNT(*) FROM "DownloadedEpisodes" WHERE EpisodeID = {}"#, eps[0]);
    assert_eq!(int(&l.app, &kept).await, Some(1), "downloaded by hand");
    l.queue(eps[1], false).await;
    let done = l.post(&format!("podcast/{pod}/complete"), json!({})).await;
    assert_eq!(done["changed"], 3);
    assert!(l.queued().await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_note_keeps_a_single_episode_and_finds_it_again() {
    let l = library(1).await;
    let (url, other) = (l.app.fixtures().url("noted.mp3"), l.app.fixtures().url("other.mp3"));
    let add = |url: &str, title: &str| json!({ "audio_url": url, "title": title });
    let noted = l.post("add_single_episode", add(&url, "Noted")).await;
    let pod = noted["podcast_id"].as_i64().unwrap();
    l.app.post("/api/data/notes").key(&l.user).json(&json!({ "episode_id": noted["episode_id"], "start": 3 })).send().await.assert_ok();

    exec(&l.app, r#"UPDATE "Podcasts" SET UnsubscribedSince = '2000-01-01 00:00:00' WHERE Subscribed = FALSE"#).await;
    assert_eq!(l.app.db().cleanup_unused_unsubscribed_podcasts().await.unwrap(), 0, "the note is a use");

    // Removed anyway and added again among others: it has no GUID, so its address tells.
    l.post("remove_podcast_id", json!({ "podcast_id": pod })).await;
    let notes = || async { l.app.get("/api/data/notes").key(&l.user).send().await.ok_json()["notes"][0].clone() };
    assert_eq!(notes().await["available"], false);
    l.post("add_single_episode", add(&other, "Other")).await;
    assert_eq!(notes().await["available"], false, "not another episode without a GUID");
    let again = l.post("add_single_episode", add(&url, "Noted")).await;
    let note = notes().await;
    assert_eq!((&note["available"], &note["episode_id"]), (&json!(true), &again["episode_id"]));
}

/// What the statistics, Rewind and the home page say about the user's listening.
async fn statistics(l: &Library) -> Value {
    let now = chrono::Utc::now();
    let get = |path: &'static str, period: Option<String>| async move {
        let mut request = l.app.get(&format!("/api/data/{path}")).key(&l.user).query("user_id", l.user.id);
        if let Some(period) = period {
            request = request.query("period", period);
        }
        request.send().await.ok_json()
    };
    json!([
        get("get_stats", None).await,
        get("get_extended_stats", None).await,
        get("listening_report", None).await,
        get("rewind", Some(now.format("%Y").to_string())).await["report"],
        get("rewind", Some(now.format("%Y-%m").to_string())).await["report"],
        get("home_overview", None).await["weekly_stats"],
    ])
}

#[tokio::test(flavor = "multi_thread")]
async fn undoing_a_bulk_completion_brings_the_statistics_back() {
    let l = library(5).await;
    // One heard before the log began, one today, the rest never.
    exec(&l.app, &format!(
        r#"INSERT INTO "UserEpisodeHistory" (UserID, EpisodeID, ListenDate, ListenDuration, ListenedSeconds) VALUES ({}, {}, '2026-02-03 04:05:06', 600, 600)"#,
        l.user.id, l.eps[0]
    ))
    .await;
    l.app.post("/api/data/progress").key(&l.user)
        .json(&json!({ "client": "web", "updates": [{ "episode_id": l.eps[1], "position": 60.0, "listened": 60.0 }] }))
        .send().await.assert_ok();
    let before = statistics(&l).await;

    let all = json!({ "episode_ids": l.eps, "is_youtube": false });
    l.post("bulk_mark_episodes_completed", all.clone()).await;
    assert_eq!(statistics(&l).await[2]["finished"], 5);
    l.post("bulk_mark_episodes_uncompleted", all.clone()).await;
    assert_eq!(statistics(&l).await, before);

    // The whole podcast at once, too.
    l.app.post(&format!("/api/data/podcast/{}/complete", l.pod)).key(&l.user).json(&json!({})).send().await.assert_ok();
    assert_eq!(statistics(&l).await[2]["finished"], 5);
    l.post("bulk_mark_episodes_uncompleted", all).await;
    assert_eq!(statistics(&l).await, before);
}
