//! Transcribing and scanning episodes for ads when they are queued rather than when they arrive.

use crate::ad_detection_llm::{feed, new_episode, podcast, publish_with_audio, remote_backends, save, start_llm_mock, status, transcript, video, wait_for_ads, wait_for_transcript};
use crate::harness::*;
use pinepods_api::services::media::MediaRef;

async fn auto_transcribe(app: &TestApp, user: &TestUser, pod: i32, body: Value) -> Value {
    let mut request = json!({ "podcast_id": pod, "user_id": user.id });
    request.as_object_mut().unwrap().extend(body.as_object().unwrap().clone());
    app.post("/api/data/adjust_auto_transcribe").key(user).json(&request).send().await.assert_ok();
    app.get("/api/data/get_auto_transcribe").key(user).query("podcast_id", pod).query("user_id", user.id).send().await.ok_json()
}

async fn auto_ads(app: &TestApp, user: &TestUser, pod: i32) {
    app.post("/api/data/adjust_auto_ad_detect")
        .key(user)
        .json(&json!({ "podcast_id": pod, "user_id": user.id, "enabled": true }))
        .send()
        .await
        .assert_ok();
}

async fn server_wide(app: &TestApp, body: Value) -> Value {
    let admin = app.admin().await.clone();
    app.post("/api/data/ai_auto_defaults").key(&admin).json(&body).send().await.ok_json()
}

async fn queue(app: &TestApp, user: &TestUser, path: &str, media: MediaRef) {
    app.post(&format!("/api/data/{path}"))
        .key(user)
        .json(&json!({ "episode_id": media.id(), "user_id": user.id, "is_youtube": media.is_video() }))
        .send()
        .await
        .assert_ok();
}

async fn count(app: &TestApp, sql: String) -> i64 {
    int(app, &sql).await.unwrap_or(0)
}

async fn downloads(app: &TestApp, user: &TestUser) -> i64 {
    count(app, format!(r#"SELECT COUNT(*) FROM "DownloadedEpisodes" WHERE UserID = {}"#, user.id)).await
}

/// Time for anything that was wrongly started to show up.
async fn settle() {
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
}

/// A user following a show, with remote transcription and ad detection set up.
async fn setup() -> (TestApp, TestUser, i32) {
    let app = TestApp::new().await;
    let (url, _) = start_llm_mock().await;
    save(&app, remote_backends(&url)).await;
    let user = app.user("listener").await;
    let pod = podcast(&app, &user).await;
    (app, user, pod)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_episode_is_downloaded_transcribed_and_scanned_once() {
    let (app, user, pod) = setup().await;
    let set = auto_transcribe(&app, &user, pod, json!({ "enabled": true, "queued_only": true })).await;
    assert_eq!(set, json!({ "enabled": true, "queued_only": true }));
    let set = auto_transcribe(&app, &user, pod, json!({ "enabled": true })).await;
    assert_eq!(set["queued_only"], true, "older apps don't send it, and don't reset it");
    auto_ads(&app, &user, pod).await;

    let fresh = new_episode(&app, &user, pod).await;
    settle().await;
    assert_eq!(transcript(&app, &user, fresh).await, Value::Null, "arriving isn't enough");

    queue(&app, &user, "queue_pod", fresh).await;
    wait_for_transcript(&app, &user, fresh).await;
    let ads = wait_for_ads(&app, &user, fresh).await;
    assert_eq!(ads[0]["start_time"], 10.0);
    assert_eq!(downloads(&app, &user).await, 1, "ads are found on the copy that is played");
    assert_eq!(text(&app, r#"SELECT AudioSource FROM "EpisodeTranscripts""#).await.as_deref(), Some("download"));

    // Queued again, played, and queued along with others: nothing is done twice.
    let made = count(&app, r#"SELECT TranscriptID FROM "EpisodeTranscripts""#.into()).await;
    queue(&app, &user, "remove_queued_pod", fresh).await;
    queue(&app, &user, "queue_bump", fresh).await;
    queue(&app, &user, "queue_pod", fresh).await;
    settle().await;
    assert_eq!(count(&app, r#"SELECT TranscriptID FROM "EpisodeTranscripts""#.into()).await, made);
    assert_eq!(app.fixtures().hits("audio/ads2.wav").len(), 1, "fetched once");
}

#[tokio::test(flavor = "multi_thread")]
async fn playing_and_bulk_adds_count_as_queueing() {
    let (app, user, pod) = setup().await;
    auto_transcribe(&app, &user, pod, json!({ "enabled": true, "queued_only": true })).await;

    let one = MediaRef::Episode(app.episode_id(&user, pod, "Episode 1").await);
    queue(&app, &user, "queue_bump", one).await;
    wait_for_transcript(&app, &user, one).await;
    assert_eq!(downloads(&app, &user).await, 0, "only ad detection needs the download");

    let two = new_episode(&app, &user, pod).await;
    let body = app
        .post("/api/data/bulk_queue_episodes")
        .key(&user)
        .json(&json!({ "episode_ids": [one.id(), two.id()], "user_id": user.id, "is_youtube": false }))
        .send()
        .await
        .ok_json();
    assert_eq!(body["processed_count"], 1, "{body}");
    wait_for_transcript(&app, &user, two).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_server_wide_setting_covers_every_podcast_and_a_podcast_can_take_every_new_episode() {
    let (app, user, pod) = setup().await;
    let set = server_wide(&app, json!({ "auto_transcribe_all": true, "auto_queued_only": true })).await;
    assert_eq!(set, json!({ "auto_transcribe_all": true, "auto_detect_ads_all": false, "auto_queued_only": true, "auto_chapters": false }));
    assert_eq!(status(&app, &user).await["auto_queued_only"], true);

    let two = new_episode(&app, &user, pod).await;
    settle().await;
    assert_eq!(transcript(&app, &user, two).await, Value::Null);
    queue(&app, &user, "queue_pod", two).await;
    wait_for_transcript(&app, &user, two).await;

    auto_transcribe(&app, &user, pod, json!({ "enabled": true })).await;
    app.feed("ads.xml", &feed(&app, 3));
    app.refresh().await;
    let three = MediaRef::Episode(app.episode_id(&user, pod, "Episode 3").await);
    wait_for_transcript(&app, &user, three).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn auto_queued_episodes_are_processed_and_share_the_automatic_download() {
    let (app, user, pod) = setup().await;
    auto_transcribe(&app, &user, pod, json!({ "enabled": true, "queued_only": true })).await;
    auto_ads(&app, &user, pod).await;
    exec(&app, r#"UPDATE "Podcasts" SET AutoQueue = TRUE, AutoDownload = TRUE"#).await;

    let fresh = new_episode(&app, &user, pod).await;
    wait_for_ads(&app, &user, fresh).await;
    assert_eq!(downloads(&app, &user).await, 1);
    assert_eq!(app.fixtures().hits("audio/ads2.wav").len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn queueing_does_nothing_when_ai_is_off_the_mode_is_off_or_the_setting_is_someone_elses() {
    let (app, user, pod) = setup().await;
    let one = MediaRef::Episode(app.episode_id(&user, pod, "Episode 1").await);
    let transcripts = || count(&app, r#"SELECT COUNT(*) FROM "EpisodeTranscripts""#.into());

    // "New episodes": queueing an older one changes nothing.
    auto_transcribe(&app, &user, pod, json!({ "enabled": true })).await;
    queue(&app, &user, "queue_pod", one).await;
    settle().await;
    assert_eq!(transcripts().await, 0);

    // Another subscriber queues it.
    auto_transcribe(&app, &user, pod, json!({ "enabled": true, "queued_only": true })).await;
    let other = app.user("other").await;
    app.subscribe(&other, &app.fixtures().url("ads.xml"), 1).await;
    queue(&app, &other, "queue_pod", one).await;
    settle().await;
    assert_eq!(transcripts().await, 0);

    let admin = app.admin().await.clone();
    app.post("/api/data/ai_enabled").key(&admin).json(&json!({ "enabled": false })).send().await.assert_ok();
    queue(&app, &user, "remove_queued_pod", one).await;
    queue(&app, &user, "queue_pod", one).await;
    settle().await;
    assert_eq!(transcripts().await, 0);
    assert_eq!(downloads(&app, &user).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_episode_that_already_has_a_transcript_is_only_scanned() {
    let (app, user, pod) = setup().await;
    let one = MediaRef::Episode(app.episode_id(&user, pod, "Episode 1").await);
    app.post("/api/data/transcribe_episode")
        .key(&user)
        .json(&json!({ "episode_id": one.id(), "user_id": user.id }))
        .send()
        .await
        .assert_ok();
    wait_for_transcript(&app, &user, one).await;
    let made = count(&app, r#"SELECT TranscriptID FROM "EpisodeTranscripts""#.into()).await;

    server_wide(&app, json!({ "auto_transcribe_all": true, "auto_detect_ads_all": true, "auto_queued_only": true })).await;
    queue(&app, &user, "queue_pod", one).await;
    wait_for_ads(&app, &user, one).await;
    assert_eq!(count(&app, r#"SELECT TranscriptID FROM "EpisodeTranscripts""#.into()).await, made);
}

#[tokio::test(flavor = "multi_thread")]
async fn queued_videos_follow_the_same_settings() {
    let app = TestApp::new().await;
    let (url, _) = start_llm_mock().await;
    save(&app, remote_backends(&url)).await;
    let user = app.user("watcher").await;
    server_wide(&app, json!({ "auto_transcribe_all": true, "auto_detect_ads_all": true, "auto_queued_only": true })).await;
    let channel = app.youtube_channel("queued").video(1, 2);
    publish_with_audio(&app, &channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    let channel = channel.video(2, 0);
    publish_with_audio(&app, &channel);
    app.refresh().await;
    let fresh = video(&app, pod, &channel, 2).await;
    settle().await;
    assert_eq!(transcript(&app, &user, fresh).await, Value::Null, "arriving isn't enough");
    queue(&app, &user, "queue_pod", fresh).await;
    wait_for_ads(&app, &user, fresh).await;
    assert_eq!(count(&app, r#"SELECT COUNT(*) FROM "EpisodeTranscripts""#.into()).await, 1);
}
