//! Podcasts gpodder clients can't fetch themselves (here a local folder) are shared under
//! Pinepods' own per-podcast RSS feed, with progress syncing both ways under its addresses.

use chrono::Utc;

use crate::gpodder::{actions_for, strings};
use crate::harness::files::{local_media_folder, mp3_bytes, ServerUrlEnv};
use crate::harness::gpodder::*;
use crate::harness::*;

const BASE: &str = "https://pinepods-feeds.example.test";

fn add_track(dir: &std::path::Path, file: &str, title: &str) {
    use id3::TagLike;
    let path = dir.join(file);
    std::fs::write(&path, mp3_bytes()).unwrap();
    let mut tag = id3::Tag::new();
    tag.set_title(title);
    tag.write_to_path(&path, id3::Version::Id3v24).unwrap();
}

/// A local podcast of one track, "Track One"; returns its podcast id.
async fn local_podcast(app: &TestApp, user: &TestUser, label: &str) -> i32 {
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

async fn enable_rss(app: &TestApp, user: &TestUser) {
    let body = app.post("/api/data/toggle_rss_feeds").key(user).send().await.ok_json();
    assert_eq!(body["enabled"], true, "{body}");
}

async fn scene(name: &str) -> GpodderScene {
    let app = TestApp::new().await;
    let user = app.user(name).await;
    let server = app.rust_gpodder_server().await;
    let password = app.enable_gpodder(&server, &user).await;
    GpodderScene { server, app, user, password }
}

/// The feed address advertised for `pod` among `urls`.
fn feed_for(urls: &[String], user_id: i32, pod: i32) -> Option<String> {
    let prefix = format!("{BASE}/rss/{user_id}?api_key=");
    let suffix = format!("&podcast_id={pod}");
    urls.iter().find(|u| u.starts_with(&prefix) && u.ends_with(&suffix)).cloned()
}

/// The stream link the feed gives `episode`.
fn stream_for(feed: &str, user_id: i32, episode: i32) -> String {
    let key = feed.split("api_key=").nth(1).unwrap().split('&').next().unwrap();
    format!("{BASE}/api/data/stream/{episode}?api_key={key}&user_id={user_id}")
}

async fn podcast_count(s: &GpodderScene) -> Option<i64> {
    int(&s.app, &format!(r#"SELECT COUNT(*) FROM "Podcasts" WHERE UserID = {}"#, s.user.id)).await
}

async fn position(s: &GpodderScene, ep: i32) -> Option<i64> {
    let sql = format!(
        r#"SELECT ListenDuration FROM "UserEpisodeHistory" WHERE UserID = {} AND EpisodeID = {ep}"#,
        s.user.id
    );
    int(&s.app, &sql).await
}

async fn record(s: &GpodderScene, ep: i32, secs: f64) {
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
async fn credentialed_feeds_are_shared_and_youtube_channels_are_not() {
    let _env = ServerUrlEnv::set(Some(BASE)).await;
    let s = scene("pf-kinds").await;
    let private = local_podcast(&s.app, &s.user, "pf-private").await;
    let youtube = local_podcast(&s.app, &s.user, "pf-youtube").await;
    let private_feed = "https://private.example.invalid/feed.xml";
    let sql = format!(
        r#"UPDATE "Podcasts" SET FeedURL = '{private_feed}', Username = 'bob', Password = 'pw'
           WHERE PodcastID = {private}"#
    );
    exec(&s.app, &sql).await;
    exec(&s.app, &format!(r#"UPDATE "Podcasts" SET IsYouTubeChannel = TRUE WHERE PodcastID = {youtube}"#)).await;
    enable_rss(&s.app, &s.user).await;

    let subs = s.device("phone").await.subscription_changes(0).await.ok_json();
    let adds = strings(&subs, "add");
    assert!(feed_for(&adds, s.user.id, private).is_some(), "the credentialed feed is shared: {subs}");
    assert!(!adds.iter().any(|u| u.contains(private_feed)), "its own address stays private: {subs}");
    assert!(feed_for(&adds, s.user.id, youtube).is_none(), "YouTube channels aren't shared: {subs}");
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
