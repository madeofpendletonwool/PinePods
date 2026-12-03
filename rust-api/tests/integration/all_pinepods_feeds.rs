//! With "Sync all podcasts through Pinepods feeds" on, every podcast is shared under its Pinepods
//! feed, not just the ones clients can't fetch themselves, and progress maps both ways.

use chrono::Utc;

use crate::gpodder::{actions_for, strings};
use crate::harness::files::{mp3_bytes, ServerUrlEnv};
use crate::harness::gpodder::*;
use crate::harness::*;
use crate::pinepods_feeds::{
    enable_rss, feed_for, local_podcast, podcast_count, position, record, scene, stream_for, BASE,
};

struct Public {
    pod: i32,
    episode: i32,
    feed: String,
    audio: String,
}

/// A public podcast of one episode with real audio behind it.
async fn public_podcast(s: &GpodderScene, label: &str) -> Public {
    let audio = s.app.fixtures().serve(&format!("{label}/ep1.mp3"), Fixture::new("audio/mpeg", mp3_bytes()));
    let show = Feed::new(&format!("Public {label} {}", s.app.tag)).episode(Episode::new(1).enclosure(&audio));
    let feed = s.app.feed(&format!("{label}.xml"), &show);
    let pod = s.app.subscribe(&s.user, &feed, 1).await;
    let episode = s.app.episode_id(&s.user, pod, "Episode 1").await;
    Public { pod, episode, feed, audio }
}

async fn share_all(s: &GpodderScene, enabled: bool) {
    let body = json!({ "enabled": enabled });
    let info = s.app.put("/api/sync/server/pinepods-feeds").key(&s.user).json(&body).send().await.ok_json();
    assert_eq!(info["pinepods_feeds"], enabled, "{info}");
}

/// A cursor past everything logged so far (the cursor trails the clock by a second, inclusive).
async fn cursor_now(phone: &GpodderClient) -> i64 {
    tokio::time::sleep(std::time::Duration::from_millis(2100)).await;
    phone.subscription_changes(0).await.ok_json()["timestamp"].as_i64().unwrap()
}

async fn download(s: &GpodderScene, episode: i32) {
    let body = json!({ "episode_id": episode, "user_id": s.user.id });
    s.app.post("/api/data/download_podcast").key(&s.user).json(&body).send().await.assert_ok();
    let sql = format!(
        r#"SELECT DownloadedLocation FROM "DownloadedEpisodes" WHERE UserID = {} AND EpisodeID = {episode}"#,
        s.user.id
    );
    eventually("episode downloaded", || async { text(&s.app, &sql).await }).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn turning_it_on_and_off_swaps_every_original_for_its_feed() {
    let _env = ServerUrlEnv::set(Some(BASE)).await;
    let s = scene("apf-toggle").await;
    let public = public_podcast(&s, "apf-toggle").await;
    let local = local_podcast(&s.app, &s.user, "apf-toggle").await;
    enable_rss(&s.app, &s.user).await;
    let off = s.app.get("/api/sync/server").key(&s.user).send().await.ok_json();
    assert_eq!(off["pinepods_feeds"], false, "off by default: {off}");

    let phone = s.device("phone").await;
    let subs = phone.subscription_changes(0).await.ok_json();
    let adds = strings(&subs, "add");
    assert!(adds.contains(&public.feed), "off: the public podcast keeps its own address: {subs}");
    assert!(feed_for(&adds, s.user.id, public.pod).is_none(), "{subs}");
    let local_url = feed_for(&adds, s.user.id, local).unwrap_or_else(|| panic!("local feed: {subs}"));

    let since = cursor_now(&phone).await;
    share_all(&s, true).await;
    let on = phone.subscription_changes(since).await.ok_json();
    let feed = feed_for(&strings(&on, "add"), s.user.id, public.pod).unwrap_or_else(|| panic!("on: {on}"));
    assert_eq!(strings(&on, "remove"), vec![public.feed.clone()], "{on}");
    assert!(!strings(&on, "add").contains(&local_url), "the local feed doesn't flap: {on}");
    let fresh = s.device("tablet").await.subscription_changes(0).await.ok_json();
    let adds = strings(&fresh, "add");
    assert!(adds.contains(&feed) && adds.contains(&local_url) && !adds.contains(&public.feed), "{fresh}");

    let since = cursor_now(&phone).await;
    share_all(&s, false).await;
    let back = phone.subscription_changes(since).await.ok_json();
    assert_eq!(strings(&back, "add"), vec![public.feed.clone()], "{back}");
    assert_eq!(strings(&back, "remove"), vec![feed.clone()], "{back}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_pushing_the_original_back_changes_nothing() {
    let _env = ServerUrlEnv::set(Some(BASE)).await;
    let s = scene("apf-force").await;
    let public = public_podcast(&s, "apf-force").await;
    enable_rss(&s.app, &s.user).await;
    share_all(&s, true).await;
    let phone = s.device("phone").await;
    let feed = feed_for(&strings(&phone.subscription_changes(0).await.ok_json(), "add"), s.user.id, public.pod);
    let feed = feed.expect("the public podcast is shared under its feed");
    let before = podcast_count(&s).await;
    let since = cursor_now(&phone).await;

    let old = s.device("old-phone").await;
    old.upload_subscription_changes(&[&public.feed], &[]).await.assert_ok();
    old.upload_subscription_changes(&[], &[&public.feed]).await.assert_ok();
    assert_eq!(podcast_count(&s).await, before, "no duplicate, no unsubscribe");
    let sql = format!(r#"SELECT COUNT(*) FROM "Podcasts" WHERE PodcastID = {} AND Subscribed = TRUE"#, public.pod);
    assert_eq!(int(&s.app, &sql).await, Some(1));

    let later = phone.subscription_changes(since).await.ok_json();
    assert!(!strings(&later, "remove").contains(&feed), "the feed doesn't flip: {later}");
    assert!(!strings(&later, "add").contains(&public.feed), "the original isn't re-advertised: {later}");
    let fresh = s.device("tablet").await.subscription_changes(0).await.ok_json();
    let adds = strings(&fresh, "add");
    assert!(adds.contains(&feed) && !adds.contains(&public.feed), "{fresh}");
}

#[tokio::test(flavor = "multi_thread")]
async fn progress_maps_both_ways_for_an_episode_not_downloaded() {
    let _env = ServerUrlEnv::set(Some(BASE)).await;
    let s = scene("apf-stream").await;
    let public = public_podcast(&s, "apf-stream").await;
    enable_rss(&s.app, &s.user).await;
    share_all(&s, true).await;
    let phone = s.device("phone").await;
    let feed = feed_for(&strings(&phone.subscription_changes(0).await.ok_json(), "add"), s.user.id, public.pod);
    let feed = feed.unwrap();
    let ep = public.episode;

    phone.upload_episode_batch(&[play_action(&feed, &public.audio, Utc::now(), 0, 90, 300)]).await.assert_ok();
    assert_eq!(position(&s, ep).await, Some(90), "a play of the enclosure under the feed moves the episode");

    record(&s, ep, 150.0).await;
    let podcast = eventually("Pinepods progress logged under the enclosure", || async {
        let eps = phone.episode_actions(0).await.ok_json();
        let a = actions_for(&eps, &public.audio).into_iter().find(|a| a["position"] == 150)?.clone();
        Some(a["podcast"].as_str().unwrap_or_default().to_string())
    })
    .await;
    assert_eq!(podcast, feed, "filed under the feed the client knows");
}

#[tokio::test(flavor = "multi_thread")]
async fn progress_maps_both_ways_for_a_downloaded_episode() {
    let _env = ServerUrlEnv::set(Some(BASE)).await;
    let s = scene("apf-download").await;
    let public = public_podcast(&s, "apf-download").await;
    download(&s, public.episode).await;
    enable_rss(&s.app, &s.user).await;
    share_all(&s, true).await;
    let phone = s.device("phone").await;
    let feed = feed_for(&strings(&phone.subscription_changes(0).await.ok_json(), "add"), s.user.id, public.pod);
    let feed = feed.unwrap();
    let ep = public.episode;
    let stream = stream_for(&feed, s.user.id, ep);

    phone.upload_episode_batch(&[play_action(&feed, &stream, Utc::now(), 0, 90, 300)]).await.assert_ok();
    assert_eq!(position(&s, ep).await, Some(90), "the server copy's link resolves to the episode");
    let later = Utc::now() + chrono::Duration::seconds(1);
    phone.upload_episode_batch(&[play_action(&feed, &public.audio, later, 0, 120, 300)]).await.assert_ok();
    assert_eq!(position(&s, ep).await, Some(120), "so does the original enclosure");

    record(&s, ep, 150.0).await;
    let podcast = eventually("Pinepods progress logged under the stream link", || async {
        let eps = phone.episode_actions(0).await.ok_json();
        let a = actions_for(&eps, &stream).into_iter().find(|a| a["position"] == 150)?.clone();
        Some(a["podcast"].as_str().unwrap_or_default().to_string())
    })
    .await;
    assert_eq!(podcast, feed);
}

#[tokio::test(flavor = "multi_thread")]
async fn external_targets_keep_the_original_addresses() {
    use pinepods_api::services::sync::engine::{self, RunMode};
    use pinepods_api::services::sync::engine_db::TargetKind;

    let _env = ServerUrlEnv::set(Some(BASE)).await;
    let s = scene("apf-target").await;
    let public = public_podcast(&s, "apf-target").await;
    download(&s, public.episode).await;
    enable_rss(&s.app, &s.user).await;
    let mock = crate::harness::mock_gpodder::MockGpodder::start().await;
    mock.add_user("remote", "remote-secret-pw");
    let db = s.app.db();
    let target = db.sync_target_save(s.user.id, TargetKind::Gpodder, &mock.base_url, "remote", "remote-secret-pw");
    let target = target.await.unwrap();
    let run = |mode| engine::run(db, &s.app.state.task_spawner, s.user.id, target, mode);
    run(RunMode::Full).await.unwrap();

    share_all(&s, true).await;
    let phone = s.device("phone").await;
    let feed = feed_for(&strings(&phone.subscription_changes(0).await.ok_json(), "add"), s.user.id, public.pod);
    let feed = feed.unwrap();
    let stream = stream_for(&feed, s.user.id, public.episode);
    phone.upload_episode_batch(&[play_action(&feed, &stream, Utc::now(), 0, 90, 300)]).await.assert_ok();
    run(RunMode::Incremental).await.unwrap();

    let ours = |r: &&crate::harness::mock_gpodder::Recorded| {
        r.body.contains("/rss/") || r.body.contains("/api/data/stream/")
    };
    assert_eq!(mock.requests().iter().filter(ours).count(), 0, "Pinepods feed addresses reached the target");
    assert_eq!(mock.subscriptions("remote"), vec![public.feed.clone()], "the target keeps the original");
    let actions = mock.episode_actions("remote");
    let played = actions.iter().any(|a| a["episode"] == public.audio.as_str() && a["position"] == 90);
    assert!(played, "the client's play reaches the target under the original enclosure: {actions:?}");
}
