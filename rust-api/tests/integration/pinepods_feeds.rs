//! Podcasts gpodder clients can't fetch themselves (local folders, feeds behind credentials,
//! YouTube channels) are shared under Pinepods' own per-podcast RSS feed, with progress syncing
//! both ways under its addresses.

use chrono::Utc;

use crate::gpodder::{actions_for, strings};
use crate::harness::files::{data_dir, local_media_folder, mp3_bytes, ServerUrlEnv};
use crate::harness::youtube::Channel;
use crate::harness::gpodder::*;
use crate::harness::*;

pub(crate) const BASE: &str = "https://pinepods-feeds.example.test";

fn add_track(dir: &std::path::Path, file: &str, title: &str) {
    use id3::TagLike;
    let path = dir.join(file);
    std::fs::write(&path, mp3_bytes()).unwrap();
    let mut tag = id3::Tag::new();
    tag.set_title(title);
    tag.write_to_path(&path, id3::Version::Id3v24).unwrap();
}

/// A local podcast of one track, "Track One"; returns its podcast id.
pub(crate) async fn local_podcast(app: &TestApp, user: &TestUser, label: &str) -> i32 {
    let name = format!("{label}-{}", app.tag);
    add_track(&local_media_folder(&name), "one.mp3", "Track One");
    let body = app
        .post("/api/data/add_local_podcast")
        .key(user)
        .json(&json!({ "user_id": user.id, "directory_path": name, "podcast_name": format!("Local {name}") }))
        .send()
        .await
        .ok_json();
    body["data"]["podcastid"].as_i64().unwrap_or_else(|| panic!("no podcast id in {body}")) as i32
}

pub(crate) async fn enable_rss(app: &TestApp, user: &TestUser) {
    let body = app.post("/api/data/toggle_rss_feeds").key(user).send().await.ok_json();
    assert_eq!(body["enabled"], true, "{body}");
}

pub(crate) async fn scene(name: &str) -> GpodderScene {
    let app = TestApp::new().await;
    let user = app.user(name).await;
    let server = app.rust_gpodder_server().await;
    let password = app.enable_gpodder(&server, &user).await;
    GpodderScene { server, app, user, password }
}

/// The feed address advertised for `pod` among `urls`.
pub(crate) fn feed_for(urls: &[String], user_id: i32, pod: i32) -> Option<String> {
    let prefix = format!("{BASE}/rss/{user_id}?api_key=");
    let suffix = format!("&podcast_id={pod}");
    urls.iter().find(|u| u.starts_with(&prefix) && u.ends_with(&suffix)).cloned()
}

/// The stream link the feed gives `episode`.
pub(crate) fn stream_for(feed: &str, user_id: i32, episode: i32) -> String {
    let key = feed.split("api_key=").nth(1).unwrap().split('&').next().unwrap();
    format!("{BASE}/api/data/stream/{episode}?api_key={key}&user_id={user_id}")
}

pub(crate) async fn podcast_count(s: &GpodderScene) -> Option<i64> {
    int(&s.app, &format!(r#"SELECT COUNT(*) FROM "Podcasts" WHERE UserID = {}"#, s.user.id)).await
}

pub(crate) async fn position(s: &GpodderScene, ep: i32) -> Option<i64> {
    let sql = format!(
        r#"SELECT ListenDuration FROM "UserEpisodeHistory" WHERE UserID = {} AND EpisodeID = {ep}"#,
        s.user.id
    );
    int(&s.app, &sql).await
}

pub(crate) async fn record(s: &GpodderScene, ep: i32, secs: f64) {
    s.app
        .post("/api/data/record_listen_duration")
        .key(&s.user)
        .json(&json!({ "episode_id": ep, "user_id": s.user.id, "listen_duration": secs }))
        .send()
        .await
        .assert_ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn local_podcasts_are_advertised_under_their_pinepods_feed() {
    let _env = ServerUrlEnv::set(Some(BASE)).await;
    let s = scene("pf-list").await;
    let first = local_podcast(&s.app, &s.user, "pf-first").await;
    enable_rss(&s.app, &s.user).await;

    let phone = s.device("phone").await;
    let subs = phone.subscription_changes(0).await.ok_json();
    let adds = strings(&subs, "add");
    let first_url = feed_for(&adds, s.user.id, first).unwrap_or_else(|| panic!("no feed for {first}: {subs}"));
    assert!(adds.iter().all(|u| !u.starts_with("local://")), "{subs}");
    // The cursor trails the clock by a second and is inclusive: take one past the first add.
    tokio::time::sleep(std::time::Duration::from_millis(2100)).await;
    let since = phone.subscription_changes(0).await.ok_json()["timestamp"].as_i64().unwrap();

    let second = local_podcast(&s.app, &s.user, "pf-second").await;
    let later = phone.subscription_changes(since).await.ok_json();
    let adds = strings(&later, "add");
    assert!(feed_for(&adds, s.user.id, second).is_some(), "{later}");
    assert!(!adds.contains(&first_url), "{later}");
    assert!(strings(&later, "remove").is_empty(), "{later}");
}

#[tokio::test(flavor = "multi_thread")]
async fn clients_syncing_the_feed_back_neither_import_nor_unsubscribe_it() {
    let _env = ServerUrlEnv::set(Some(BASE)).await;
    let s = scene("pf-back").await;
    let pod = local_podcast(&s.app, &s.user, "pf-back").await;
    enable_rss(&s.app, &s.user).await;
    let phone = s.device("phone").await;
    let subs = phone.subscription_changes(0).await.ok_json();
    let url = feed_for(&strings(&subs, "add"), s.user.id, pod).unwrap();
    let before = podcast_count(&s).await;

    phone.upload_subscription_changes(&[&url], &[]).await.assert_ok();
    assert_eq!(podcast_count(&s).await, before, "adding the feed back imports nothing");

    phone.upload_subscription_changes(&[], &[&url]).await.assert_ok();
    let sql = format!(r#"SELECT COUNT(*) FROM "Podcasts" WHERE PodcastID = {pod} AND Subscribed = TRUE"#);
    let subscribed = int(&s.app, &sql).await;
    assert_eq!(subscribed, Some(1), "removing the feed keeps the local podcast");
    let tablet = s.device("tablet").await;
    let subs = tablet.subscription_changes(0).await.ok_json();
    assert!(strings(&subs, "add").contains(&url), "the feed is advertised again: {subs}");
}

#[tokio::test(flavor = "multi_thread")]
async fn progress_syncs_both_ways_under_the_feed_addresses() {
    let _env = ServerUrlEnv::set(Some(BASE)).await;
    let s = scene("pf-progress").await;
    let pod = local_podcast(&s.app, &s.user, "pf-progress").await;
    enable_rss(&s.app, &s.user).await;
    let ep = s.app.episode_id(&s.user, pod, "Track One").await;
    let phone = s.device("phone").await;
    let subs = phone.subscription_changes(0).await.ok_json();
    let url = feed_for(&strings(&subs, "add"), s.user.id, pod).unwrap();
    let stream = stream_for(&url, s.user.id, ep);

    phone.upload_episode_batch(&[play_action(&url, &stream, Utc::now(), 0, 90, 300)]).await.assert_ok();
    assert_eq!(position(&s, ep).await, Some(90), "a client's play moves the local episode");

    record(&s, ep, 150.0).await;
    let (podcast, pos) = eventually("Pinepods progress logged under the stream link", || async {
        let eps = phone.episode_actions(0).await.ok_json();
        let a = actions_for(&eps, &stream).into_iter().find(|a| a["position"] == 150)?.clone();
        Some((a["podcast"].as_str().unwrap_or_default().to_string(), a["position"].clone()))
    })
    .await;
    assert_eq!((podcast, pos), (url.clone(), json!(150)));
    let sql = format!(
        r#"SELECT COUNT(*) FROM "GpodderSyncEpisodeActions" WHERE UserID = {} AND EpisodeURL LIKE 'local://%'"#,
        s.user.id
    );
    let n = int(&s.app, &sql).await;
    assert_eq!(n, Some(0), "local paths never reach the log");
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_shared_without_rss_feeds_or_a_server_url() {
    let env = ServerUrlEnv::set(Some(BASE)).await;
    let s = scene("pf-off").await;
    let pod = local_podcast(&s.app, &s.user, "pf-off").await;
    let ep = s.app.episode_id(&s.user, pod, "Track One").await;
    let phone = s.device("phone").await;
    let shared = |body: &Value| strings(body, "add").iter().any(|u| u.contains("/rss/"));

    let subs = phone.subscription_changes(0).await.ok_json();
    assert!(!shared(&subs), "RSS feeds off: {subs}");
    record(&s, ep, 60.0).await;
    assert_eq!(phone.episode_actions(0).await.ok_json()["actions"], json!([]));

    drop(env);
    let _env = ServerUrlEnv::set(None).await;
    enable_rss(&s.app, &s.user).await;
    let subs = phone.subscription_changes(0).await.ok_json();
    assert!(!shared(&subs), "no SERVER_URL: {subs}");
    record(&s, ep, 90.0).await;
    assert_eq!(phone.episode_actions(0).await.ok_json()["actions"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn credentialed_feeds_are_shared_under_their_pinepods_feed() {
    let _env = ServerUrlEnv::set(Some(BASE)).await;
    let s = scene("pf-kinds").await;
    let private = local_podcast(&s.app, &s.user, "pf-private").await;
    let private_feed = "https://private.example.invalid/feed.xml";
    let sql = format!(
        r#"UPDATE "Podcasts" SET FeedURL = '{private_feed}', Username = 'bob', Password = 'pw'
           WHERE PodcastID = {private}"#
    );
    exec(&s.app, &sql).await;
    enable_rss(&s.app, &s.user).await;

    let subs = s.device("phone").await.subscription_changes(0).await.ok_json();
    let adds = strings(&subs, "add");
    assert!(feed_for(&adds, s.user.id, private).is_some(), "the credentialed feed is shared: {subs}");
    assert!(!adds.iter().any(|u| u.contains(private_feed)), "its own address stays private: {subs}");
}

/// The stream link the feed gives YouTube `video`.
fn video_link(feed: &str, user_id: i32, video: i32) -> String {
    let key = feed.split("api_key=").nth(1).unwrap().split('&').next().unwrap();
    format!("{BASE}/api/data/stream/{video}?api_key={key}&type=youtube&user_id={user_id}")
}

/// A subscribed YouTube channel of two videos: `(podcast, channel)`.
async fn youtube_channel(s: &GpodderScene, name: &str) -> (i32, Channel) {
    let channel = s.app.youtube_channel(name).video(1, 2).video(2, 1);
    s.app.publish_channel(&channel);
    (s.app.subscribe_channel(&s.user, &channel, 30).await, channel)
}

async fn video_id(s: &GpodderScene, pod: i32, youtube_id: &str) -> i32 {
    let sql =
        format!(r#"SELECT VideoID FROM "YouTubeVideos" WHERE PodcastID = {pod} AND YouTubeVideoID = '{youtube_id}'"#);
    int(&s.app, &sql).await.unwrap_or_else(|| panic!("no video {youtube_id}")) as i32
}

async fn video_position(s: &GpodderScene, video: i32) -> Option<i64> {
    let sql = format!(
        r#"SELECT ListenDuration FROM "UserVideoHistory" WHERE UserID = {} AND VideoID = {video}"#,
        s.user.id
    );
    int(&s.app, &sql).await
}

async fn video_progress(s: &GpodderScene, video: i32, position: f64) {
    let update = json!({ "episode_id": video, "is_youtube": true, "position": position, "listened": 10.0 });
    s.app.post("/api/data/progress").key(&s.user).json(&json!({ "updates": [update] })).send().await.assert_ok();
}

/// Pinepods' own log rows for `episode_url`.
async fn own_rows(s: &GpodderScene, episode_url: &str) -> Option<i64> {
    let sql = format!(
        r#"SELECT COUNT(*) FROM "GpodderSyncEpisodeActions"
           WHERE UserID = {} AND EpisodeURL = '{episode_url}' AND Origin = 'pinepods'"#,
        s.user.id
    );
    int(&s.app, &sql).await
}

#[tokio::test(flavor = "multi_thread")]
async fn youtube_channels_are_shared_under_their_pinepods_feed() {
    let _env = ServerUrlEnv::set(Some(BASE)).await;
    let s = scene("pf-yt-feed").await;
    let (pod, channel) = youtube_channel(&s, "pf-yt-feed").await;
    enable_rss(&s.app, &s.user).await;

    let subs = s.device("phone").await.subscription_changes(0).await.ok_json();
    let adds = strings(&subs, "add");
    let url = feed_for(&adds, s.user.id, pod).unwrap_or_else(|| panic!("the channel is shared: {subs}"));
    assert!(!adds.iter().any(|u| u.contains("youtube.com")), "{subs}");

    let key = url.split("api_key=").nth(1).unwrap().split('&').next().unwrap().to_string();
    let feed = s.app.get(&format!("/api/feed/{}", s.user.id)).query("api_key", &key).query("podcast_id", pod);
    let xml = feed.send().await.text();
    let first = video_id(&s, pod, &channel.video_id(1)).await;
    for n in [1, 2] {
        let link = video_link(&url, s.user.id, video_id(&s, pod, &channel.video_id(n)).await);
        assert!(xml.contains(&link.replace('&', "&amp;")), "the feed lists video {n} by {link}:\n{xml}");
    }

    let dir = data_dir().join("downloads/youtube");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{}.mp3", channel.video_id(1))), mp3_bytes()).unwrap();
    let stream = |key: &str| {
        let path = format!("/api/data/stream/{first}");
        s.app.get(&path).query("api_key", key).query("type", "youtube").query("user_id", s.user.id)
    };
    let resp = stream(&key).send().await;
    resp.assert_ok();
    let other = local_podcast(&s.app, &s.user, "pf-yt-other").await;
    let other_key = s.app.db().get_or_create_podcast_rss_key(s.user.id, other).await.unwrap();
    assert!(!stream(&other_key).send().await.is_success(), "another podcast's key doesn't cover the video");
}

#[tokio::test(flavor = "multi_thread")]
async fn youtube_progress_syncs_both_ways_under_the_stream_links() {
    let _env = ServerUrlEnv::set(Some(BASE)).await;
    let s = scene("pf-yt-progress").await;
    let (pod, channel) = youtube_channel(&s, "pf-yt-progress").await;
    enable_rss(&s.app, &s.user).await;
    let video = video_id(&s, pod, &channel.video_id(1)).await;
    let phone = s.device("phone").await;
    let url = feed_for(&strings(&phone.subscription_changes(0).await.ok_json(), "add"), s.user.id, pod).unwrap();
    let link = video_link(&url, s.user.id, video);

    phone.upload_episode_batch(&[play_action(&url, &link, Utc::now(), 0, 90, 601)]).await.assert_ok();
    assert_eq!(video_position(&s, video).await, Some(90), "a client's play moves the video");
    let sql = format!(
        r#"SELECT COUNT(*) FROM "GpodderSyncEpisodeActions" WHERE UserID = {} AND EpisodeID IS NOT NULL"#,
        s.user.id
    );
    assert_eq!(int(&s.app, &sql).await, Some(0), "the link names no episode");
    assert_eq!(own_rows(&s, &link).await, Some(0), "a client's play isn't echoed");

    // Another user's link, or one for an episode id, never touches this video.
    let stranger = link.replace(&format!("user_id={}", s.user.id), &format!("user_id={}", s.user.id + 1000));
    let later = Utc::now() + chrono::Duration::seconds(1);
    phone.upload_episode_batch(&[play_action(&url, &stranger, later, 0, 300, 601)]).await.assert_ok();
    assert_eq!(video_position(&s, video).await, Some(90));

    video_progress(&s, video, 150.0).await;
    let pos = eventually("Pinepods video progress logged under the stream link", || async {
        let eps = phone.episode_actions(0).await.ok_json();
        let a = actions_for(&eps, &link).into_iter().find(|a| a["position"] == 150)?.clone();
        Some((a["podcast"].as_str().unwrap_or_default().to_string(), a["guid"].clone()))
    })
    .await;
    assert_eq!(pos, (url.clone(), json!(link.clone())));
    video_progress(&s, video, 160.0).await;
    assert_eq!(own_rows(&s, &link).await, Some(1), "progress coalesces into one row");

    // Republishing finds the state already logged.
    s.app.db().gpodder_publish_episode_state(s.user.id).await.unwrap();
    assert_eq!(own_rows(&s, &link).await, Some(1), "no duplicate when published");
}

#[tokio::test(flavor = "multi_thread")]
async fn youtube_progress_from_before_sharing_is_published_once() {
    let _env = ServerUrlEnv::set(Some(BASE)).await;
    let s = scene("pf-yt-publish").await;
    let (pod, channel) = youtube_channel(&s, "pf-yt-publish").await;
    let video = video_id(&s, pod, &channel.video_id(2)).await;
    video_progress(&s, video, 120.0).await;
    enable_rss(&s.app, &s.user).await;

    let db = s.app.db();
    assert!(db.gpodder_publish_episode_state(s.user.id).await.unwrap() >= 1);
    let phone = s.device("phone").await;
    let url = feed_for(&strings(&phone.subscription_changes(0).await.ok_json(), "add"), s.user.id, pod).unwrap();
    let link = video_link(&url, s.user.id, video);
    let eps = phone.episode_actions(0).await.ok_json();
    let played = actions_for(&eps, &link);
    assert_eq!(played.len(), 1, "{eps}");
    assert_eq!((played[0]["podcast"].clone(), played[0]["position"].clone()), (json!(url), json!(120)));

    assert_eq!(db.gpodder_publish_episode_state(s.user.id).await.unwrap(), 0);
    assert_eq!(own_rows(&s, &link).await, Some(1));
}

#[tokio::test(flavor = "multi_thread")]
async fn external_targets_never_get_pinepods_feeds() {
    use pinepods_api::services::sync::engine::{self, RunMode};
    use pinepods_api::services::sync::engine_db::TargetKind;

    let _env = ServerUrlEnv::set(Some(BASE)).await;
    let s = scene("pf-target").await;
    let pod = local_podcast(&s.app, &s.user, "pf-target").await;
    enable_rss(&s.app, &s.user).await;
    let ep = s.app.episode_id(&s.user, pod, "Track One").await;
    record(&s, ep, 60.0).await;
    let mock = crate::harness::mock_gpodder::MockGpodder::start().await;
    mock.add_user("remote", "remote-secret-pw");
    let db = s.app.db();
    let target = db.sync_target_save(s.user.id, TargetKind::Gpodder, &mock.base_url, "remote", "remote-secret-pw");
    let target = target.await.unwrap();
    let run = |mode| engine::run(db, &s.app.state.task_spawner, s.user.id, target, mode);
    run(RunMode::Full).await.unwrap();

    // After the full sync, so these go out (or don't) through the incremental log push.
    let phone = s.device("phone").await;
    let url = feed_for(&strings(&phone.subscription_changes(0).await.ok_json(), "add"), s.user.id, pod).unwrap();
    let stream = stream_for(&url, s.user.id, ep);
    phone.upload_episode_batch(&[play_action(&url, &stream, Utc::now(), 0, 90, 300)]).await.assert_ok();
    // A client filing the stream link under some other podcast address.
    let elsewhere = "https://elsewhere.example.invalid/feed.xml";
    phone.upload_episode_batch(&[play_action(elsewhere, &stream, Utc::now(), 0, 95, 300)]).await.assert_ok();
    record(&s, ep, 150.0).await;
    let logged = |table: &str, column: &str| {
        format!(r#"SELECT COUNT(*) FROM "{table}" WHERE UserID = {} AND {column} LIKE '{BASE}%'"#, s.user.id)
    };
    assert!(int(&s.app, &logged("GpodderSyncSubscriptions", "PodcastURL")).await > Some(0));
    assert!(int(&s.app, &logged("GpodderSyncEpisodeActions", "EpisodeURL")).await > Some(0));
    run(RunMode::Incremental).await.unwrap();

    let leaked: Vec<_> = mock
        .requests()
        .into_iter()
        .filter(|r| r.body.contains("/rss/") || r.body.contains("/api/data/stream/") || r.path.contains("/rss/"))
        .collect();
    assert!(leaked.is_empty(), "Pinepods feed addresses reached the target: {:?}", leaked.len());
}
