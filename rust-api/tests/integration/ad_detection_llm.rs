//! Ad detection through a remote LLM (OpenAI-compatible or Anthropic) that the API calls itself:
//! without the AI sidecar, and bypassing it when it is connected. Also the automatic runs on new
//! episodes with only remote backends, and the server-wide auto switches. YouTube videos go through the
//! same pipeline, manually and automatically.

use std::sync::{Arc, Mutex};

use axum::extract::{Multipart, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use pinepods_api::services::media::MediaRef;

use crate::harness::files::{data_dir, wav_with_gap};
use crate::harness::http::TestResponse;
use crate::harness::mock_ai::SPONSOR_LINE;
use crate::harness::youtube::Channel;
use crate::harness::*;

#[derive(Clone, Debug)]
pub struct Chat {
    path: String,
    headers: HeaderMap,
    body: Value,
}

pub type Chats = Arc<Mutex<Vec<Chat>>>;

/// An OpenAI-compatible transcription + chat server and an Anthropic Messages endpoint. The first
/// chat request is rate-limited; the rest name the segment holding [`SPONSOR_LINE`] as the ad.
pub async fn start_llm_mock() -> (String, Chats) {
    let chats: Chats = Arc::default();
    let app = Router::new()
        .route("/v1/audio/transcriptions", post(transcriptions))
        .route("/v1/chat/completions", post(chat))
        .route("/v1/messages", post(chat))
        .with_state(chats.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (url, chats)
}

async fn transcriptions(mut form: Multipart) -> Json<Value> {
    while let Ok(Some(field)) = form.next_field().await {
        let _ = field.bytes().await;
    }
    Json(json!({
        "text": "",
        "segments": [
            { "start": 0.0, "end": 10.0, "text": "welcome to the show" },
            { "start": 10.0, "end": 20.0, "text": SPONSOR_LINE },
            { "start": 20.0, "end": 25.0, "text": "back to the conversation" },
        ],
    }))
}

async fn chat(
    State(chats): State<Chats>,
    uri: axum::http::Uri,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let first = {
        let mut all = chats.lock().unwrap();
        all.push(Chat { path: uri.path().to_string(), headers, body: body.clone() });
        all.len() == 1
    };
    if first {
        return (StatusCode::TOO_MANY_REQUESTS, [("Retry-After", "0")], "slow down").into_response();
    }
    let prompt = body["messages"].as_array().unwrap().last().unwrap()["content"].as_str().unwrap().to_string();
    let index: i64 = prompt
        .lines()
        .find(|l| l.contains(SPONSOR_LINE))
        .and_then(|l| l.split(':').next())
        .and_then(|i| i.parse().ok())
        .expect("the sponsor segment is in the prompt");
    let reply = format!("Here you go:\n{{\"ads\": [{{\"start_index\": {index}, \"end_index\": {index}}}]}}");
    if uri.path().ends_with("/messages") {
        Json(json!({ "content": [{ "type": "text", "text": reply }] })).into_response()
    } else {
        Json(json!({ "choices": [{ "message": { "role": "assistant", "content": reply } }] })).into_response()
    }
}

pub async fn save(app: &TestApp, body: Value) {
    let admin = app.admin().await.clone();
    app.post("/api/data/ai_settings").key(&admin).json(&body).send().await.assert_ok();
}

pub async fn status(app: &TestApp, user: &TestUser) -> Value {
    app.get("/api/data/ai_status").key(user).send().await.ok_json()
}

async fn detect(app: &TestApp, user: &TestUser, media: MediaRef) -> TestResponse {
    app.post("/api/data/detect_ads")
        .key(user)
        .json(&json!({ "episode_id": media.id(), "user_id": user.id, "is_youtube": media.is_video() }))
        .send()
        .await
}

pub async fn skip_segments(app: &TestApp, user: &TestUser, media: MediaRef) -> TestResponse {
    app.get("/api/data/episode_skip_segments")
        .key(user)
        .query("episode_id", media.id())
        .query("user_id", user.id)
        .query("is_youtube", media.is_video())
        .send()
        .await
}

pub async fn wait_for_ads(app: &TestApp, user: &TestUser, media: MediaRef) -> Vec<Value> {
    eventually("ads detected", || async {
        let body = skip_segments(app, user, media).await.ok_json();
        let ads: Vec<Value> =
            body["segments"].as_array().unwrap().iter().filter(|s| s["kind"] == "ad").cloned().collect();
        (!ads.is_empty()).then_some(ads)
    })
    .await
}

pub fn feed(app: &TestApp, episodes: u32) -> Feed {
    (1..=episodes).fold(Feed::new(&format!("Ad Show {}", app.tag)), |feed, n| {
        let audio = app.fixtures().serve(&format!("audio/ads{n}.wav"), Fixture::new("audio/wav", wav_with_gap(10, 5)));
        feed.episode(Episode::new(n).enclosure(&audio))
    })
}

pub async fn podcast(app: &TestApp, user: &TestUser) -> i32 {
    app.subscribe(user, &app.feed("ads.xml", &feed(app, 1)), 1).await
}

async fn episode(app: &TestApp, user: &TestUser) -> MediaRef {
    let pod = podcast(app, user).await;
    MediaRef::Episode(app.episode_id(user, pod, "Episode 1").await)
}

/// Publishes a second episode and refreshes, returning its id.
pub async fn new_episode(app: &TestApp, user: &TestUser, pod: i32) -> MediaRef {
    app.feed("ads.xml", &feed(app, 2));
    app.refresh().await;
    MediaRef::Episode(app.episode_id(user, pod, "Episode 2").await)
}

/// Publishes `channel` with its videos' audio already on the server, since the yt-dlp stub writes none.
pub fn publish_with_audio(app: &TestApp, channel: &Channel) {
    let dir = data_dir().join("downloads/youtube");
    std::fs::create_dir_all(&dir).unwrap();
    for v in &channel.videos {
        std::fs::write(dir.join(format!("{}.mp3", v.id)), wav_with_gap(10, 5)).unwrap();
    }
    app.publish_channel(channel);
}

pub async fn video(app: &TestApp, pod: i32, channel: &Channel, n: u32) -> MediaRef {
    let sql = format!(
        r#"SELECT VideoID FROM "YouTubeVideos" WHERE PodcastID = {pod} AND YouTubeVideoID = '{}'"#,
        channel.video_id(n)
    );
    MediaRef::Video(int(app, &sql).await.expect("video stored") as i32)
}

async fn transcript_response(app: &TestApp, user: &TestUser, media: MediaRef) -> TestResponse {
    app.get("/api/data/episode_transcript")
        .key(user)
        .query("episode_id", media.id())
        .query("user_id", user.id)
        .query("is_youtube", media.is_video())
        .send()
        .await
}

pub async fn transcript(app: &TestApp, user: &TestUser, media: MediaRef) -> Value {
    transcript_response(app, user, media).await.ok_json()["transcript"].clone()
}

pub async fn wait_for_transcript(app: &TestApp, user: &TestUser, media: MediaRef) {
    eventually("transcript complete", || async {
        (transcript(app, user, media).await["status"] == "complete").then_some(())
    })
    .await
}

pub fn remote_backends(url: &str) -> Value {
    json!({
        "transcription_model": "base",
        "transcription_backend": "openai",
        "transcription_url": url,
        "llm_backend": "remote",
        "llm_model": "qwen3.8-flash-next",
        "llm_url": url,
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remote_llm_detects_ads_without_the_sidecar() {
    let app = TestApp::new().await;
    let (url, chats) = start_llm_mock().await;
    let user = app.user("listener").await;
    let episode = episode(&app, &user).await;
    let settings = |llm_url: &str| {
        json!({
            "transcription_model": "base",
            "transcription_backend": "openai",
            "transcription_url": url,
            "llm_backend": "remote",
            "llm_model": "qwen3.8-flash-next",
            "llm_url": llm_url,
            "llm_api_key": "llm-secret",
        })
    };

    save(&app, settings("")).await;
    let st = status(&app, &user).await;
    assert_eq!(st["ad_detection_available"], false, "no LLM URL yet: {st}");
    assert_eq!(st["ad_removal_ready"], false, "{st}");
    detect(&app, &user, episode).await.assert_status(503);

    save(&app, settings(&url)).await;
    let st = status(&app, &user).await;
    assert_eq!(st["sidecar_available"], false, "{st}");
    assert_eq!(st["ad_detection_available"], true, "{st}");
    assert_eq!(st["ad_removal_ready"], true, "{st}");
    assert_eq!(st["remote_ad_detection"], true, "{st}");

    detect(&app, &user, episode).await.assert_ok();
    let ads = wait_for_ads(&app, &user, episode).await;
    assert_eq!(ads.len(), 1, "{ads:?}");
    assert_eq!(ads[0]["start_time"], 10.0);
    assert_eq!(ads[0]["end_time"], 20.0);

    let sent = chats.lock().unwrap().clone();
    assert_eq!(sent.len(), 2, "one rate-limited attempt, then a retry");
    for chat in &sent {
        assert_eq!(chat.path, "/v1/chat/completions");
        assert_eq!(chat.headers.get("authorization").unwrap(), "Bearer llm-secret");
        assert_eq!(chat.body["model"], "qwen3.8-flash-next");
        assert_eq!(chat.body["max_tokens"], 4096, "a reply's token budget");
        assert_eq!(chat.body["messages"][0]["role"], "system");
        assert!(chat.body["messages"][0]["content"].as_str().unwrap().contains("sponsor reads"));
        let prompt = chat.body["messages"][1]["content"].as_str().unwrap();
        assert!(prompt.contains(&format!("1: [10-20] {SPONSOR_LINE}")), "{prompt}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_anthropic_llm_is_called_directly_and_its_key_never_reaches_the_browser() {
    let app = TestApp::new().await;
    app.connect_ai().await;
    let (url, chats) = start_llm_mock().await;
    let user = app.user("listener").await;
    let episode = episode(&app, &user).await;
    let model = format!("claude-{}", app.tag);
    save(&app, json!({
        "transcription_model": "base",
        "llm_backend": "anthropic",
        "llm_model": model,
        "llm_url": url,
        "llm_api_key": "very-secret-llm-key",
    }))
    .await;

    let admin = app.admin().await.clone();
    let shown = app.get("/api/data/ai_settings").key(&admin).send().await;
    assert!(!shown.text().contains("very-secret-llm-key"), "{}", shown.text());
    assert_eq!(shown.json()["settings"]["has_api_key"], true);

    detect(&app, &user, episode).await.assert_ok();
    let ads = wait_for_ads(&app, &user, episode).await;
    assert_eq!((ads[0]["start_time"].as_f64(), ads[0]["end_time"].as_f64()), (Some(10.0), Some(20.0)));

    let sent = chats.lock().unwrap().clone();
    let chat = sent.last().expect("asked the LLM");
    assert_eq!(chat.path, "/v1/messages");
    assert_eq!(chat.headers.get("x-api-key").unwrap(), "very-secret-llm-key");
    assert_eq!(chat.headers.get("anthropic-version").unwrap(), "2023-06-01");
    assert_eq!(chat.body["model"], model.as_str());
    assert!(chat.body["system"].as_str().unwrap().contains("sponsor reads"));
    assert_eq!(chat.body["messages"].as_array().unwrap().len(), 1);
    let via_sidecar = app.env.ai.requests("/chat");
    assert!(via_sidecar.iter().all(|r| r.body["llm"]["model"] != model.as_str()), "bypasses the sidecar");
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_models_are_listed_without_the_sidecar() {
    let app = TestApp::new().await;
    let models = Router::new().route(
        "/v1/models",
        axum::routing::get(|| async { Json(json!({ "data": [{ "id": "qwen3.8-flash-next" }] })) }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(listener, models).await;
    });

    let admin = app.admin().await.clone();
    app.get("/api/data/ai_models").key(&admin).send().await.assert_status(503);
    let body = app.get("/api/data/ai_models").key(&admin).query("remote_url", &url).send().await.ok_json();
    assert_eq!(body["models"]["llm_remote"], json!(["qwen3.8-flash-next"]), "{body}");
    assert_eq!(body["models"]["llm_local"], json!([]), "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn new_episodes_of_an_opted_in_podcast_are_transcribed_and_scanned_without_the_sidecar() {
    let app = TestApp::new().await;
    let (url, _) = start_llm_mock().await;
    save(&app, remote_backends(&url)).await;
    let user = app.user("listener").await;
    let pod = podcast(&app, &user).await;
    for path in ["/api/data/adjust_auto_transcribe", "/api/data/adjust_auto_ad_detect"] {
        app.post(path)
            .key(&user)
            .json(&json!({ "podcast_id": pod, "user_id": user.id, "enabled": true }))
            .send()
            .await
            .assert_ok();
    }

    let fresh = new_episode(&app, &user, pod).await;
    wait_for_transcript(&app, &user, fresh).await;
    let ads = wait_for_ads(&app, &user, fresh).await;
    assert_eq!(ads[0]["start_time"], 10.0);
    assert_eq!(status(&app, &user).await["sidecar_available"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn server_wide_switches_transcribe_and_scan_every_podcast() {
    let app = TestApp::new().await;
    let (url, _) = start_llm_mock().await;
    save(&app, remote_backends(&url)).await;
    let user = app.user("listener").await;
    let pod = podcast(&app, &user).await;
    let both = json!({ "auto_transcribe_all": true, "auto_detect_ads_all": true });

    let st = status(&app, &user).await;
    assert_eq!((st["auto_transcribe_all"].clone(), st["auto_detect_ads_all"].clone()), (json!(false), json!(false)));
    app.post("/api/data/ai_auto_defaults").key(&user).json(&both).send().await.assert_status(403);
    let admin = app.admin().await.clone();
    let set = app.post("/api/data/ai_auto_defaults").key(&admin).json(&both).send().await.ok_json();
    assert_eq!(set, json!({ "auto_transcribe_all": true, "auto_detect_ads_all": true, "auto_queued_only": false, "auto_chapters": false }));
    let st = status(&app, &user).await;
    assert_eq!((st["auto_transcribe_all"].clone(), st["auto_detect_ads_all"].clone()), (json!(true), json!(true)));

    let fresh = new_episode(&app, &user, pod).await;
    wait_for_transcript(&app, &user, fresh).await;
    wait_for_ads(&app, &user, fresh).await;
    let first = MediaRef::Episode(app.episode_id(&user, pod, "Episode 1").await);
    assert_eq!(transcript(&app, &user, first).await, Value::Null, "older episodes are left alone");

    let only_transcribe = json!({ "auto_detect_ads_all": false });
    let set = app.post("/api/data/ai_auto_defaults").key(&admin).json(&only_transcribe).send().await.ok_json();
    assert_eq!(set, json!({ "auto_transcribe_all": true, "auto_detect_ads_all": false, "auto_queued_only": false, "auto_chapters": false }), "absent keeps");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_video_is_transcribed_and_scanned_for_ads_on_request() {
    let app = TestApp::new().await;
    let (url, _) = start_llm_mock().await;
    save(&app, remote_backends(&url)).await;
    let user = app.user("watcher").await;
    let channel = app.youtube_channel("talks").video(1, 1);
    publish_with_audio(&app, &channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    let video = video(&app, pod, &channel, 1).await;

    app.post("/api/data/transcribe_episode")
        .key(&user)
        .json(&json!({ "episode_id": video.id(), "user_id": user.id, "is_youtube": true }))
        .send()
        .await
        .assert_ok();
    wait_for_transcript(&app, &user, video).await;
    let srt = app.get("/api/data/episode_transcript_export")
        .key(&user)
        .query("episode_id", video.id())
        .query("user_id", user.id)
        .query("is_youtube", true)
        .query("format", "srt")
        .send()
        .await;
    srt.assert_ok();
    assert!(srt.text().contains(SPONSOR_LINE), "{}", srt.text());

    detect(&app, &user, video).await.assert_ok();
    let ads = wait_for_ads(&app, &user, video).await;
    assert_eq!((ads[0]["start_time"].as_f64(), ads[0]["end_time"].as_f64()), (Some(10.0), Some(20.0)));
    let stored = format!(r#"SELECT COUNT(*) FROM "EpisodeSkipSegments" WHERE VideoID = {}"#, video.id());
    assert_eq!(int(&app, &stored).await, Some(1), "stored against the video");

    let review = |is_youtube: bool| {
        app.post("/api/data/adjust_ad_segment_review").key(&user).json(&json!({
            "segment_id": ads[0]["segment_id"], "user_id": user.id, "status": "confirmed", "is_youtube": is_youtube,
        }))
    };
    review(false).send().await.assert_status(404);
    review(true).send().await.assert_ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn new_videos_of_an_opted_in_channel_are_transcribed_and_scanned() {
    let app = TestApp::new().await;
    let (url, _) = start_llm_mock().await;
    save(&app, remote_backends(&url)).await;
    let user = app.user("watcher").await;
    let channel = app.youtube_channel("auto").video(1, 2);
    publish_with_audio(&app, &channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    for path in ["/api/data/adjust_auto_transcribe", "/api/data/adjust_auto_ad_detect"] {
        app.post(path)
            .key(&user)
            .json(&json!({ "podcast_id": pod, "user_id": user.id, "enabled": true }))
            .send()
            .await
            .assert_ok();
    }

    let channel = channel.video(2, 0);
    publish_with_audio(&app, &channel);
    app.refresh().await;
    let fresh = video(&app, pod, &channel, 2).await;
    wait_for_transcript(&app, &user, fresh).await;
    let ads = wait_for_ads(&app, &user, fresh).await;
    assert_eq!(ads[0]["start_time"], 10.0);
    let older = video(&app, pod, &channel, 1).await;
    assert_eq!(transcript(&app, &user, older).await, Value::Null, "older videos are left alone");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_subscribers_reach_a_videos_ai_data() {
    let app = TestApp::new().await;
    let (url, chats) = start_llm_mock().await;
    save(&app, remote_backends(&url)).await;
    let owner = app.user("owner").await;
    let other = app.user("other").await;
    let channel = app.youtube_channel("private").video(1, 1);
    publish_with_audio(&app, &channel);
    let pod = app.subscribe_channel(&owner, &channel, 30).await;
    let video = video(&app, pod, &channel, 1).await;
    crate::rss_transcripts::seed_transcript(&app, video, "complete").await;
    exec(&app, &format!(
        r#"INSERT INTO "EpisodeSkipSegments" (VideoID, Kind, StartTime, EndTime, Source)
           VALUES ({}, 'ad', 10.0, 20.0, 'llm')"#,
        video.id()
    ))
    .await;
    let segment = int(&app, &format!(r#"SELECT SegmentID FROM "EpisodeSkipSegments" WHERE VideoID = {}"#, video.id()))
        .await
        .unwrap();
    let export = |user: &TestUser| {
        app.get("/api/data/episode_transcript_export")
            .key(user)
            .query("episode_id", video.id())
            .query("user_id", user.id)
            .query("is_youtube", true)
            .query("format", "txt")
    };

    let segments = skip_segments(&app, &owner, video).await.ok_json();
    assert_eq!(segments["segments"][0]["start_time"], 10.0, "{segments}");
    assert_eq!(transcript(&app, &owner, video).await["status"], "complete");
    export(&owner).send().await.assert_ok();
    let internal = |user: &TestUser| {
        let url = format!("pinepods-internal://transcript/youtube/{}", video.id());
        app.post("/api/data/fetch_transcript").key(user).json(&json!({ "url": url }))
    };
    assert_eq!(internal(&owner).send().await.ok_json()["success"], true);
    internal(&other).send().await.assert_status(404);

    let body = |user: &TestUser| json!({ "episode_id": video.id(), "user_id": user.id, "is_youtube": true });
    app.post("/api/data/transcribe_episode").key(&other).json(&body(&other)).send().await.assert_status(404);
    detect(&app, &other, video).await.assert_status(404);
    transcript_response(&app, &other, video).await.assert_status(404);
    export(&other).send().await.assert_status(404);
    skip_segments(&app, &other, video).await.assert_status(404);
    app.post("/api/data/adjust_ad_segment_review")
        .key(&other)
        .json(&json!({ "segment_id": segment, "user_id": other.id, "status": "rejected", "is_youtube": true }))
        .send()
        .await
        .assert_status(404);
    assert!(chats.lock().unwrap().is_empty(), "nothing ran for the other user");
}

async fn review(app: &TestApp, user: &TestUser, segment: &Value, status: &str) -> TestResponse {
    app.post("/api/data/adjust_ad_segment_review")
        .key(user)
        .json(&json!({ "segment_id": segment["segment_id"], "user_id": user.id, "status": status, "is_youtube": true }))
        .send()
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_video_skips_what_ai_found_and_what_sponsorblock_knows() {
    let app = TestApp::new().await;
    let (url, _) = start_llm_mock().await;
    save(&app, remote_backends(&url)).await;
    let user = app.user("watcher").await;
    let channel = app.youtube_channel("both").video(1, 1);
    publish_with_audio(&app, &channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    let video = video(&app, pod, &channel, 1).await;
    // The first is the ad AI finds, give or take; the last isn't in the default categories.
    for (kind, start, end) in [("sponsor", 9.0, 21.5), ("selfpromo", 60.0, 70.0), ("intro", 100.0, 110.0)] {
        exec(&app, &format!(
            r#"INSERT INTO "EpisodeSkipSegments" (VideoID, Kind, StartTime, EndTime, Source)
               VALUES ({}, '{kind}', {start}, {end}, 'sponsorblock')"#,
            video.id()
        ))
        .await;
    }
    let sponsorblock = |on: bool| {
        app.post("/api/data/update_sponsorblock_settings").key(&user).json(&json!({ "user_id": user.id, "enabled": on }))
    };
    let shown = || async {
        let body = skip_segments(&app, &user, video).await.ok_json();
        assert_eq!((&body["is_youtube"], &body["ad_audio"]), (&json!(true), &Value::Null));
        body["segments"].as_array().unwrap().clone()
    };
    let brief = |segments: &[Value]| -> Vec<(String, f64, String)> {
        let field = |s: &Value, k: &str| s[k].as_str().unwrap().to_string();
        segments.iter().map(|s| (field(s, "source"), s["start_time"].as_f64().unwrap(), field(s, "status"))).collect()
    };
    let row = |source: &str, start: f64, status: &str| (source.to_string(), start, status.to_string());

    detect(&app, &user, video).await.assert_ok();
    wait_for_ads(&app, &user, video).await;
    assert_eq!(brief(&shown().await), [row("auto-ad", 10.0, "active")], "SponsorBlock is off for this user");

    sponsorblock(true).send().await.assert_ok();
    let both = shown().await;
    assert_eq!(
        brief(&both),
        [row("sponsorblock", 9.0, "active"), row("auto-ad", 10.0, "active"), row("sponsorblock", 60.0, "active")]
    );
    review(&app, &user, &both[0], "rejected").await.assert_status(404);

    // An ad the user wants to hear isn't skipped because SponsorBlock knows it too.
    review(&app, &user, &both[1], "rejected").await.assert_ok();
    assert_eq!(brief(&shown().await), [row("auto-ad", 10.0, "rejected"), row("sponsorblock", 60.0, "active")]);

    // Looking for ads again leaves SponsorBlock's alone.
    app.post("/api/data/detect_ads")
        .key(&user)
        .json(&json!({ "episode_id": video.id(), "user_id": user.id, "is_youtube": true, "force": true }))
        .send()
        .await
        .assert_ok();
    eventually("ads found again", || async {
        (brief(&shown().await).iter().any(|s| s.0 == "auto-ad" && s.2 == "active")).then_some(())
    })
    .await;
    assert_eq!(shown().await.len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn subscribers_of_a_channel_share_what_was_made_of_a_video() {
    let app = TestApp::new().await;
    let (url, chats) = start_llm_mock().await;
    save(&app, remote_backends(&url)).await;
    let (one, two) = (app.user("one").await, app.user("two").await);
    let channel = app.youtube_channel("shared").video(1, 1);
    publish_with_audio(&app, &channel);
    let first = app.subscribe_channel(&one, &channel, 30).await;
    let second = app.subscribe_channel(&two, &channel, 30).await;
    let (ours, theirs) = (video(&app, first, &channel, 1).await, video(&app, second, &channel, 1).await);
    assert_ne!(ours, theirs, "a row for each subscriber");

    detect(&app, &one, ours).await.assert_ok();
    wait_for_ads(&app, &one, ours).await;
    let asked = chats.lock().unwrap().len();
    // Without the audio, only a copy can work.
    std::fs::remove_file(data_dir().join(format!("downloads/youtube/{}.mp3", channel.video_id(1)))).unwrap();

    detect(&app, &two, theirs).await.assert_ok();
    let ads = wait_for_ads(&app, &two, theirs).await;
    assert_eq!((ads[0]["start_time"].as_f64(), ads[0]["end_time"].as_f64()), (Some(10.0), Some(20.0)));
    assert_eq!(transcript(&app, &two, theirs).await["status"], "complete");
    assert_eq!(chats.lock().unwrap().len(), asked, "the model wasn't asked again");

    // Each decides for themselves.
    review(&app, &two, &ads[0], "rejected").await.assert_ok();
    let mine = skip_segments(&app, &one, ours).await.ok_json();
    assert_eq!(mine["segments"][0]["status"], "active");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_channels_back_catalogue_is_not_transcribed_when_subscribing() {
    let app = TestApp::new().await;
    let (url, _) = start_llm_mock().await;
    save(&app, remote_backends(&url)).await;
    let admin = app.admin().await.clone();
    app.post("/api/data/ai_auto_defaults").key(&admin).json(&json!({ "auto_transcribe_all": true })).send().await.assert_ok();
    let user = app.user("watcher").await;
    let channel = app.youtube_channel("catalogue").video(1, 2).video(2, 1);
    publish_with_audio(&app, &channel);
    let pod = app.subscribe_channel(&user, &channel, 30).await;
    let channel = channel.video(3, 0);
    publish_with_audio(&app, &channel);
    app.refresh().await;
    let fresh = video(&app, pod, &channel, 3).await;
    wait_for_transcript(&app, &user, fresh).await;
    assert_eq!(int(&app, r#"SELECT COUNT(*) FROM "EpisodeTranscripts""#).await, Some(1));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_ad_prompt_can_be_changed_and_reset() {
    let app = TestApp::new().await;
    let admin = app.admin().await.clone();
    let base = json!({ "transcription_model": "base", "llm_backend": "local", "llm_model": "m" });
    let with = |extra: Value| {
        let mut body = base.clone();
        for (k, v) in extra.as_object().unwrap() {
            body[k] = v.clone();
        }
        body
    };
    let settings = || async {
        app.get("/api/data/ai_settings").key(&admin).send().await.ok_json()["settings"].clone()
    };

    save(&app, base.clone()).await;
    let s = settings().await;
    assert_eq!(s["ad_system_prompt"], Value::Null, "{s}");
    assert_eq!(s["ad_instruction"], Value::Null, "{s}");
    assert!(s["ad_system_prompt_default"].as_str().unwrap().contains("advertisements and sponsor reads"));
    assert!(s["ad_instruction_default"].as_str().unwrap().contains("start_index"));

    let custom = json!({ "ad_system_prompt": "Our rules.", "ad_instruction": "Our task." });
    save(&app, with(custom)).await;
    let s = settings().await;
    assert_eq!(s["ad_system_prompt"], "Our rules.");
    assert_eq!(s["ad_instruction"], "Our task.");

    // Fields left out keep what is stored.
    save(&app, base.clone()).await;
    let s = settings().await;
    assert_eq!(s["ad_system_prompt"], "Our rules.");
    assert_eq!(s["ad_instruction"], "Our task.");

    // Empty strings clear them.
    save(&app, with(json!({ "ad_system_prompt": " ", "ad_instruction": "" }))).await;
    let s = settings().await;
    assert_eq!(s["ad_system_prompt"], Value::Null, "{s}");
    assert_eq!(s["ad_instruction"], Value::Null, "{s}");
}

#[tokio::test(flavor = "multi_thread")]
async fn detection_uses_the_admin_and_podcast_prompts() {
    let app = TestApp::new().await;
    let (url, chats) = start_llm_mock().await;
    let admin = app.admin().await.clone();
    let user = app.user("listener").await;
    let pod = podcast(&app, &user).await;
    let ep = MediaRef::Episode(app.episode_id(&user, pod, "Episode 1").await);

    let mut settings = remote_backends(&url);
    settings["ad_system_prompt"] = json!("Mark only sponsor reads as ads.");
    settings["ad_instruction"] = json!("Reply with the JSON only.");
    save(&app, settings).await;

    let rules = json!({ "podcast_id": pod, "prompt": "This show's Patreon plug counts as an ad." });
    app.post("/api/data/podcast_ad_prompt").key(&admin).json(&rules).send().await.assert_ok();
    let shown = app.get("/api/data/podcast_ad_prompt").key(&admin).query("podcast_id", pod).send().await.ok_json();
    assert_eq!(shown["prompt"], rules["prompt"]);

    detect(&app, &user, ep).await.assert_ok();
    wait_for_ads(&app, &user, ep).await;
    let sent = chats.lock().unwrap().clone();
    let chat = sent.last().expect("asked the LLM");
    let system = chat.body["messages"][0]["content"].as_str().unwrap();
    assert!(system.starts_with("Mark only sponsor reads as ads."), "{system}");
    assert!(system.ends_with("\n\nAdditional rules for this podcast:\nThis show's Patreon plug counts as an ad."), "{system}");
    let prompt = chat.body["messages"][1]["content"].as_str().unwrap();
    assert!(prompt.starts_with("Reply with the JSON only."), "{prompt}");

    // The rules follow the feed: another subscriber's copy of the podcast has them too.
    let partner = app.user("partner").await;
    let partner_pod = app.subscribe(&partner, &app.fixtures().url("ads.xml"), 1).await;
    let shown = app.get("/api/data/podcast_ad_prompt").key(&admin).query("podcast_id", partner_pod).send().await.ok_json();
    assert_eq!(shown["prompt"], rules["prompt"]);

    // Only admins see or change them.
    for resp in [
        app.get("/api/data/podcast_ad_prompt").key(&partner).query("podcast_id", pod).send().await,
        app.post("/api/data/podcast_ad_prompt").key(&partner)
            .json(&json!({ "podcast_id": pod, "prompt": "mine" })).send().await,
    ] {
        assert_eq!(resp.status, 403);
    }

    // An empty prompt clears the rules.
    app.post("/api/data/podcast_ad_prompt").key(&admin)
        .json(&json!({ "podcast_id": pod, "prompt": "" })).send().await.assert_ok();
    let shown = app.get("/api/data/podcast_ad_prompt").key(&admin).query("podcast_id", pod).send().await.ok_json();
    assert_eq!(shown["prompt"], Value::Null, "{shown}");
}
