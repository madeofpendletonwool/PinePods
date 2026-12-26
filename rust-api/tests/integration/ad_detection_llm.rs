//! Ad detection through a remote LLM (OpenAI-compatible or Anthropic) that the API calls itself:
//! without the AI sidecar, and bypassing it when it is connected. Also the automatic runs on new
//! episodes with only remote backends, and the server-wide auto switches.

use std::sync::{Arc, Mutex};

use axum::extract::{Multipart, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};

use crate::harness::files::wav_with_gap;
use crate::harness::http::TestResponse;
use crate::harness::mock_ai::SPONSOR_LINE;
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

async fn detect(app: &TestApp, user: &TestUser, episode: i32) -> TestResponse {
    app.post("/api/data/detect_ads")
        .key(user)
        .json(&json!({ "episode_id": episode, "user_id": user.id }))
        .send()
        .await
}

pub async fn wait_for_ads(app: &TestApp, user: &TestUser, episode: i32) -> Vec<Value> {
    eventually("ads detected", || async {
        let body = app.get("/api/data/episode_skip_segments")
            .key(user)
            .query("episode_id", episode)
            .query("user_id", user.id)
            .send()
            .await
            .ok_json();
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

async fn episode(app: &TestApp, user: &TestUser) -> i32 {
    let pod = podcast(app, user).await;
    app.episode_id(user, pod, "Episode 1").await
}

/// Publishes a second episode and refreshes, returning its id.
pub async fn new_episode(app: &TestApp, user: &TestUser, pod: i32) -> i32 {
    app.feed("ads.xml", &feed(app, 2));
    app.refresh().await;
    app.episode_id(user, pod, "Episode 2").await
}

pub async fn transcript(app: &TestApp, user: &TestUser, episode: i32) -> Value {
    app.get("/api/data/episode_transcript")
        .key(user)
        .query("episode_id", episode)
        .query("user_id", user.id)
        .send()
        .await
        .ok_json()["transcript"]
        .clone()
}

pub async fn wait_for_transcript(app: &TestApp, user: &TestUser, episode: i32) {
    eventually("transcript complete", || async {
        (transcript(app, user, episode).await["status"] == "complete").then_some(())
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
        assert_eq!(chat.body["max_tokens"], 1024);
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
    let via_sidecar = app.env.ai.requests("/detect_ads");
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
    assert_eq!(set, json!({ "auto_transcribe_all": true, "auto_detect_ads_all": true, "auto_queued_only": false }));
    let st = status(&app, &user).await;
    assert_eq!((st["auto_transcribe_all"].clone(), st["auto_detect_ads_all"].clone()), (json!(true), json!(true)));

    let fresh = new_episode(&app, &user, pod).await;
    wait_for_transcript(&app, &user, fresh).await;
    wait_for_ads(&app, &user, fresh).await;
    let first = app.episode_id(&user, pod, "Episode 1").await;
    assert_eq!(transcript(&app, &user, first).await, Value::Null, "older episodes are left alone");

    let only_transcribe = json!({ "auto_detect_ads_all": false });
    let set = app.post("/api/data/ai_auto_defaults").key(&admin).json(&only_transcribe).send().await.ok_json();
    assert_eq!(set, json!({ "auto_transcribe_all": true, "auto_detect_ads_all": false, "auto_queued_only": false }), "absent keeps");
}
