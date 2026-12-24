//! SponsorBlock segments of YouTube videos, against a stub of its API: only asked for users who
//! turned it on, by hash prefix, and handed to the players filtered by the user's categories.

use pinepods_api::services::sponsorblock::run_due;

use crate::harness::youtube::Channel;
use crate::harness::*;

fn hash(video_id: &str) -> String {
    pinepods_api::services::http::content_hash(video_id)
}

fn api_path(video_id: &str) -> String {
    format!("sponsorblock/api/skipSegments/{}", &hash(video_id)[..4])
}

fn segment(category: &str, start: f64, end: f64, video_duration: f64) -> Value {
    json!({ "category": category, "actionType": "skip", "segment": [start, end], "UUID": "x", "videoDuration": video_duration, "locked": 0, "votes": 1 })
}

/// Answer the video's prefix with these segments, next to another video sharing the prefix.
fn publish(app: &TestApp, video_id: &str, segments: Vec<Value>) {
    let body = json!([
        { "videoID": "someoneElse", "hash": "0", "segments": [segment("sponsor", 1.0, 500.0, 0.0)] },
        { "videoID": video_id, "hash": hash(video_id), "segments": segments },
    ]);
    app.fixtures().serve(&api_path(video_id), Fixture::new("application/json", body.to_string()));
}

async fn check(app: &TestApp) {
    run_due(&app.state.db_pool, &app.state.config).await.expect("SponsorBlock run");
}

/// Make every video due again.
async fn due_again(app: &TestApp) {
    exec(app, r#"UPDATE "YouTubeVideos" SET SponsorBlockNextCheck = '2020-01-01 00:00:00'"#).await;
}

async fn opt_in(app: &TestApp, user: &TestUser, categories: Option<&[&str]>) -> Value {
    let mut body = json!({ "user_id": user.id, "enabled": true });
    if let Some(categories) = categories {
        body["categories"] = json!(categories);
    }
    app.post("/api/data/update_sponsorblock_settings").key(user).json(&body).send().await.ok_json()
}

async fn segments(app: &TestApp, user: &TestUser, video: i64) -> Vec<Value> {
    let body = app
        .get(&format!("/api/data/episode_skip_segments?episode_id={video}&user_id={}&is_youtube=true", user.id))
        .key(user)
        .send()
        .await
        .ok_json();
    assert_eq!(body["is_youtube"], true, "older servers ignore the parameter, so apps look for this");
    body["segments"].as_array().unwrap().clone()
}

fn ranges(segments: &[Value]) -> Vec<(f64, f64)> {
    segments.iter().map(|s| (s["start_time"].as_f64().unwrap(), s["end_time"].as_f64().unwrap())).collect()
}

async fn db_id(app: &TestApp, pod: i32, channel: &Channel, n: u32) -> i64 {
    int(app, &format!(r#"SELECT VideoID FROM "YouTubeVideos" WHERE PodcastID = {pod} AND YouTubeVideoID = '{}'"#, channel.video_id(n)))
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_asked_until_a_user_opts_in() {
    let app = TestApp::new().await;
    let user = app.user("watcher").await;
    let channel = app.youtube_channel("sboff").video(1, 0);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    let (yt, video) = (channel.video_id(1), db_id(&app, pod, &channel, 1).await);
    publish(&app, &yt, vec![segment("sponsor", 30.0, 60.5, 601.2)]);

    let settings = app.get(&format!("/api/data/sponsorblock_settings?user_id={}", user.id)).key(&user).send().await.ok_json();
    assert_eq!(settings, json!({ "available": true, "enabled": false, "categories": ["sponsor", "selfpromo", "interaction"] }));
    check(&app).await;
    assert!(app.fixtures().hits(&api_path(&yt)).is_empty(), "off by default");

    opt_in(&app, &user, None).await;
    check(&app).await;
    let hits = app.fixtures().hits(&api_path(&yt));
    assert_eq!(hits.len(), 1);
    let sent = format!("{} {:?} {:?}", hits[0].path, hits[0].query, hits[0].headers);
    assert!(!sent.contains(&yt) && !sent.contains(&hash(&yt)[..5]), "only the hash prefix is sent: {sent}");
    assert_eq!(hits[0].headers.get("user-agent").map(String::as_str), Some("PinePods/1.0"));

    let found = segments(&app, &user, video).await;
    assert_eq!(ranges(&found), vec![(30.0, 60.5)]);
    assert_eq!(
        (&found[0]["kind"], &found[0]["status"], &found[0]["source"], &found[0]["category"]),
        (&json!("ad"), &json!("active"), &json!("sponsorblock"), &json!("sponsor")),
        "the shape every player already skips"
    );

    // Turned off again, nothing is skipped.
    app.post("/api/data/update_sponsorblock_settings").key(&user).json(&json!({ "user_id": user.id, "enabled": false })).send().await.assert_ok();
    assert!(segments(&app, &user, video).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn each_user_skips_the_categories_they_picked() {
    let app = TestApp::new().await;
    let (one, two, off) = (app.user("one").await, app.user("two").await, app.user("off").await);
    let channel = app.youtube_channel("sbcats").video(1, 0);
    app.publish_channel(&channel);
    let yt = channel.video_id(1);
    publish(&app, &yt, vec![
        segment("intro", 0.0, 12.0, 601.0),
        segment("sponsor", 100.0, 160.0, 601.0),
        segment("selfpromo", 160.2, 170.0, 601.0),
        // Submitted when the video was longer.
        segment("sponsor", 300.0, 330.0, 700.0),
    ]);
    let mut videos = Vec::new();
    for user in [&one, &two, &off] {
        let pod = app.subscribe_channel(user, &channel, 30).await;
        videos.push(db_id(&app, pod, &channel, 1).await);
    }
    opt_in(&app, &one, None).await;
    let stored = opt_in(&app, &two, Some(&["selfpromo", "intro"])).await;
    assert_eq!(stored["categories"], json!(["selfpromo", "intro"]));
    check(&app).await;
    assert_eq!(app.fixtures().hits(&api_path(&yt)).len(), 1, "asked once for every subscriber");

    assert_eq!(ranges(&segments(&app, &one, videos[0]).await), vec![(100.0, 170.0)], "adjoining segments are one skip");
    assert_eq!(ranges(&segments(&app, &two, videos[1]).await), vec![(0.0, 12.0), (160.2, 170.0)]);
    assert!(segments(&app, &off, videos[2]).await.is_empty());

    // Other categories apply at once, without asking again.
    opt_in(&app, &two, Some(&[])).await;
    assert!(segments(&app, &two, videos[1]).await.is_empty());
    assert_eq!(app.fixtures().hits(&api_path(&yt)).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn new_videos_are_checked_again_until_they_are_old() {
    let app = TestApp::new().await;
    let user = app.user("watcher").await;
    let channel = app.youtube_channel("sblate").video(1, 0).video(2, 20);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    let (new, old) = (channel.video_id(1), channel.video_id(2));
    let video = db_id(&app, pod, &channel, 1).await;
    opt_in(&app, &user, None).await;

    // No fixture yet: 404, nobody has submitted anything.
    check(&app).await;
    check(&app).await;
    assert_eq!(app.fixtures().hits(&api_path(&new)).len(), 1, "not asked again right away");
    let pending = int(&app, &format!(r#"SELECT COUNT(*) FROM "YouTubeVideos" WHERE PodcastID = {pod} AND SponsorBlockNextCheck IS NOT NULL"#)).await;
    assert_eq!(pending, Some(1), "the 20-day-old video was asked about once");
    assert_eq!(app.fixtures().hits(&api_path(&old)).len(), 1);

    publish(&app, &new, vec![segment("sponsor", 10.0, 40.0, 601.0)]);
    due_again(&app).await;
    check(&app).await;
    assert_eq!(ranges(&segments(&app, &user, video).await), vec![(10.0, 40.0)]);

    // A corrected submission replaces the old one, and a withdrawn one goes.
    publish(&app, &new, vec![segment("sponsor", 12.0, 38.0, 601.0)]);
    due_again(&app).await;
    check(&app).await;
    assert_eq!(ranges(&segments(&app, &user, video).await), vec![(12.0, 38.0)]);
    app.fixtures().remove(&api_path(&new));
    due_again(&app).await;
    check(&app).await;
    assert!(segments(&app, &user, video).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_service_is_left_alone() {
    let app = TestApp::new().await;
    let user = app.user("watcher").await;
    let channel = app.youtube_channel("sbdown").video(1, 0).video(2, 0);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    opt_in(&app, &user, None).await;
    publish(&app, &channel.video_id(1), vec![segment("sponsor", 10.0, 40.0, 601.0)]);
    check(&app).await;
    let video = db_id(&app, pod, &channel, 1).await;
    assert_eq!(segments(&app, &user, video).await.len(), 1);

    for n in [1, 2] {
        app.fixtures().serve(&api_path(&channel.video_id(n)), Fixture::new("text/plain", "down").status(503));
    }
    let hits = || [1, 2].iter().map(|n| app.fixtures().hits(&api_path(&channel.video_id(*n))).len()).sum::<usize>();
    let before = hits();
    due_again(&app).await;
    check(&app).await;
    assert_eq!(hits(), before + 1, "one failure ends the run");
    due_again(&app).await;
    check(&app).await;
    assert_eq!(hits(), before + 1, "and the next runs wait");
    assert_eq!(segments(&app, &user, video).await.len(), 1, "stored segments stay");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_admin_can_turn_it_off() {
    let app = TestApp::with_config(|c| c.api.sponsorblock_enabled = false).await;
    let user = app.user("watcher").await;
    let channel = app.youtube_channel("sbadmin").video(1, 0);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    let video = db_id(&app, pod, &channel, 1).await;
    // On and with segments from before the admin turned it off.
    pinepods_api::services::sponsorblock::set_settings(app.db(), user.id, true, None).await.unwrap();
    exec(&app, &format!(r#"INSERT INTO "EpisodeSkipSegments" (VideoID, Kind, StartTime, EndTime, Source) VALUES ({video}, 'sponsor', 1, 9, 'sponsorblock')"#)).await;

    check(&app).await;
    assert!(app.fixtures().hits(&api_path(&channel.video_id(1))).is_empty());
    assert!(segments(&app, &user, video).await.is_empty());
    let settings = app.get(&format!("/api/data/sponsorblock_settings?user_id={}", user.id)).key(&user).send().await.ok_json();
    assert_eq!(settings["available"], false);
    app.post("/api/data/update_sponsorblock_settings")
        .key(&user)
        .json(&json!({ "user_id": user.id, "enabled": true }))
        .send()
        .await
        .assert_status(403);
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_and_segments_are_private() {
    let app = TestApp::new().await;
    let (user, other) = (app.user("owner").await, app.user("other").await);
    let channel = app.youtube_channel("sbpriv").video(1, 0);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    let video = db_id(&app, pod, &channel, 1).await;
    opt_in(&app, &other, None).await;

    app.get(&format!("/api/data/sponsorblock_settings?user_id={}", user.id)).key(&other).send().await.assert_status(403);
    app.post("/api/data/update_sponsorblock_settings").key(&other).json(&json!({ "user_id": user.id, "enabled": true })).send().await.assert_status(403);
    app.get(&format!("/api/data/episode_skip_segments?episode_id={video}&user_id={}&is_youtube=true", other.id))
        .key(&other)
        .send()
        .await
        .assert_status(404);
    app.post("/api/data/update_sponsorblock_settings")
        .key(&user)
        .json(&json!({ "user_id": user.id, "enabled": true, "categories": ["sponsor", "everything"] }))
        .send()
        .await
        .assert_status(400);
    // A video's number isn't an episode's.
    app.get(&format!("/api/data/episode_skip_segments?episode_id={video}&user_id={}", user.id)).key(&user).send().await.assert_status(404);
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_video_removes_its_segments() {
    let app = TestApp::new().await;
    let user = app.user("watcher").await;
    let channel = app.youtube_channel("sbgone").video(1, 0);
    app.publish_channel(&channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    publish(&app, &channel.video_id(1), vec![segment("sponsor", 10.0, 40.0, 601.0)]);
    opt_in(&app, &user, None).await;
    check(&app).await;
    let count = || int(&app, r#"SELECT COUNT(*) FROM "EpisodeSkipSegments" WHERE Source = 'sponsorblock'"#);
    assert_eq!(count().await, Some(1));
    app.db().remove_youtube_channel_by_id(pod, user.id).await.unwrap();
    assert_eq!(count().await, Some(0));
}
