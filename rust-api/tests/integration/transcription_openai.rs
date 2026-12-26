//! Transcription through an OpenAI-compatible `/audio/transcriptions` server, with no AI
//! sidecar connected: settings, chunked uploads, and the stored transcript.

use std::sync::{Arc, Mutex};

use axum::extract::{Multipart, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router};

use crate::harness::*;

const ALLOWED_FIELDS: [&str; 4] = ["file", "model", "response_format", "language"];

#[derive(Clone, Debug)]
struct Upload {
    auth: Option<String>,
    model: String,
    language: Option<String>,
    response_format: String,
    file: Vec<u8>,
}

type Uploads = Arc<Mutex<Vec<Upload>>>;

/// A server that only accepts the fields PinePods should send and answers every chunk with
/// `chunk N` and no segments.
async fn start_openai_mock() -> (String, Uploads) {
    let uploads: Uploads = Arc::default();
    let app = Router::new().route("/v1/audio/transcriptions", post(transcriptions)).with_state(uploads.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (url, uploads)
}

async fn transcriptions(
    State(uploads): State<Uploads>,
    headers: HeaderMap,
    mut form: Multipart,
) -> Result<Json<Value>, (StatusCode, String)> {
    let bad = |m: String| (StatusCode::BAD_REQUEST, m);
    let mut upload = Upload {
        auth: headers.get("authorization").and_then(|v| v.to_str().ok()).map(str::to_string),
        model: String::new(),
        language: None,
        response_format: String::new(),
        file: Vec::new(),
    };
    while let Some(field) = form.next_field().await.map_err(|e| bad(e.to_string()))? {
        let name = field.name().unwrap_or_default().to_string();
        if !ALLOWED_FIELDS.contains(&name.as_str()) {
            return Err(bad(format!("unexpected field {name}")));
        }
        let bytes = field.bytes().await.map_err(|e| bad(e.to_string()))?.to_vec();
        let text = String::from_utf8_lossy(&bytes).to_string();
        match name.as_str() {
            "file" => upload.file = bytes,
            "model" => upload.model = text,
            "language" => upload.language = Some(text),
            _ => upload.response_format = text,
        }
    }
    let n = {
        let mut all = uploads.lock().unwrap();
        all.push(upload);
        all.len()
    };
    Ok(Json(json!({ "text": format!("chunk {n}"), "language": "en", "segments": [] })))
}

/// 25 s of a 440 Hz tone as 16 kHz mono WAV.
fn sine_wav() -> Vec<u8> {
    let out = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i", "sine=frequency=440:duration=25:sample_rate=16000"])
        .args(["-ac", "1", "-f", "wav", "-"])
        .output()
        .expect("ffmpeg on PATH");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

fn openai_settings(url: &str, extra: Value) -> Value {
    let mut body = json!({
        "transcription_model": "base",
        "llm_backend": "local",
        "transcription_backend": "openai",
        "transcription_url": url,
    });
    body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    body
}

async fn save(app: &TestApp, body: Value) {
    let admin = app.admin().await.clone();
    app.post("/api/data/ai_settings").key(&admin).json(&body).send().await.assert_ok();
}

async fn settings(app: &TestApp) -> Value {
    let admin = app.admin().await.clone();
    app.get("/api/data/ai_settings").key(&admin).send().await.ok_json()["settings"].clone()
}

/// `HH:MM:SS,mmm` → seconds.
fn srt_seconds(t: &str) -> f64 {
    let (hms, ms) = t.split_once(',').unwrap();
    let parts: Vec<f64> = hms.split(':').map(|p| p.parse().unwrap()).collect();
    parts[0] * 3600.0 + parts[1] * 60.0 + parts[2] + ms.parse::<f64>().unwrap() / 1000.0
}

#[tokio::test(flavor = "multi_thread")]
async fn an_openai_compatible_server_transcribes_in_chunks_without_the_sidecar() {
    let app = TestApp::new().await;
    let (url, uploads) = start_openai_mock().await;
    save(&app, openai_settings(&url, json!({
        "transcription_api_key": "asr-secret",
        "transcription_remote_model": "my-whisper",
        "transcription_language": "en",
        "transcription_chunk_seconds": 10,
    })))
    .await;

    let user = app.user("listener").await;
    let audio = app.fixtures().serve("audio/tone.wav", Fixture::new("audio/wav", sine_wav()));
    let feed = Feed::new(&format!("Tone Show {}", app.tag)).episode(Episode::new(1).enclosure(&audio));
    let pod = app.subscribe(&user, &app.feed("tone.xml", &feed), 1).await;
    let episode = app.episode_id(&user, pod, "Episode 1").await;

    let status = app.get("/api/data/ai_status").key(&user).send().await.ok_json();
    assert_eq!(status["available"], true, "{status}");
    assert_eq!(status["transcription_ready"], true, "{status}");
    assert_eq!(status["sidecar_available"], false, "{status}");
    app.post("/api/data/detect_ads")
        .key(&user)
        .json(&json!({ "episode_id": episode, "user_id": user.id }))
        .send()
        .await
        .assert_status(503);

    app.post("/api/data/transcribe_episode")
        .key(&user)
        .json(&json!({ "episode_id": episode, "user_id": user.id }))
        .send()
        .await
        .assert_ok();
    let transcript = eventually("transcript finished", || async {
        let t = app.get("/api/data/episode_transcript")
            .key(&user)
            .query("episode_id", episode)
            .query("user_id", user.id)
            .send()
            .await
            .ok_json()["transcript"]
            .clone();
        matches!(t["status"].as_str(), Some("complete" | "failed")).then_some(t)
    })
    .await;
    assert_eq!(transcript["status"], "complete", "{transcript}");

    let sent = uploads.lock().unwrap().clone();
    assert_eq!(sent.len(), 3, "25 s in chunks of at most 10 s");
    for upload in &sent {
        assert_eq!(upload.auth.as_deref(), Some("Bearer asr-secret"));
        assert_eq!(upload.model, "my-whisper");
        assert_eq!(upload.language.as_deref(), Some("en"));
        assert_eq!(upload.response_format, "verbose_json");
        assert!(upload.file.starts_with(b"RIFF"), "chunks are WAV");
    }

    let srt = app.get("/api/data/episode_transcript_export")
        .key(&user)
        .query("episode_id", episode)
        .query("user_id", user.id)
        .query("format", "srt")
        .send()
        .await;
    srt.assert_ok();
    let text = srt.text();
    let cues: Vec<(f64, f64, String)> = text
        .trim()
        .split("\n\n")
        .map(|cue| {
            let lines: Vec<&str> = cue.lines().collect();
            let (start, end) = lines[1].split_once(" --> ").unwrap();
            (srt_seconds(start), srt_seconds(end), lines[2].to_string())
        })
        .collect();
    assert_eq!(cues.len(), 3, "{text}");
    assert_eq!(cues.iter().map(|c| c.2.as_str()).collect::<Vec<_>>(), ["chunk 1", "chunk 2", "chunk 3"]);
    assert_eq!(cues[0].0, 0.0, "{text}");
    for pair in cues.windows(2) {
        assert!((pair[0].1 - pair[1].0).abs() < 0.01, "chunks are contiguous: {text}");
        assert!((7.4..=10.01).contains(&(pair[0].1 - pair[0].0)), "cut near the chunk length: {text}");
    }
    assert!((cues[2].1 - 25.0).abs() < 0.05, "ends with the audio: {text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn transcription_settings_round_trip_without_returning_the_key() {
    let app = TestApp::new().await;
    let fresh = settings(&app).await;
    assert_eq!(fresh["transcription_backend"], "sidecar", "{fresh}");
    assert_eq!(fresh["transcription_chunk_seconds"], 600, "{fresh}");
    assert_eq!(fresh["transcription_at_once"], 1, "{fresh}");
    assert_eq!(fresh["has_transcription_api_key"], false, "{fresh}");

    save(&app, openai_settings("http://asr.example.invalid/v1", json!({
        "transcription_api_key": "very-secret-asr-key",
        "transcription_remote_model": "large-v3",
        "transcription_language": "de",
        "transcription_chunk_seconds": 5,
        "transcription_at_once": 99,
    })))
    .await;
    let admin = app.admin().await.clone();
    let shown = app.get("/api/data/ai_settings").key(&admin).send().await;
    assert!(!shown.text().contains("very-secret-asr-key"), "{}", shown.text());
    let s = shown.json()["settings"].clone();
    assert_eq!(s["transcription_backend"], "openai", "{s}");
    assert_eq!(s["transcription_url"], "http://asr.example.invalid/v1", "{s}");
    assert_eq!(s["transcription_remote_model"], "large-v3", "{s}");
    assert_eq!(s["transcription_language"], "de", "{s}");
    assert_eq!(s["transcription_chunk_seconds"], 10, "clamped up: {s}");
    assert_eq!(s["transcription_at_once"], 8, "clamped down: {s}");
    assert_eq!(s["has_transcription_api_key"], true, "{s}");

    // An older client that knows nothing of these fields leaves them alone.
    save(&app, json!({ "transcription_model": "base", "llm_backend": "local" })).await;
    let s = settings(&app).await;
    assert_eq!(s["transcription_backend"], "openai", "{s}");
    assert_eq!(s["transcription_at_once"], 8, "{s}");
    assert_eq!(s["has_transcription_api_key"], true, "{s}");

    save(&app, openai_settings("http://asr.example.invalid/v1", json!({ "transcription_chunk_seconds": 9999 }))).await;
    let s = settings(&app).await;
    assert_eq!(s["transcription_chunk_seconds"], 780, "clamped down: {s}");
    assert_eq!(s["has_transcription_api_key"], true, "blank keeps the key: {s}");

    save(&app, openai_settings("http://asr.example.invalid/v1", json!({ "clear_transcription_api_key": true }))).await;
    assert_eq!(settings(&app).await["has_transcription_api_key"], false);

    save(&app, openai_settings("", json!({}))).await;
    let user = app.user("listener").await;
    let status = app.get("/api/data/ai_status").key(&user).send().await.ok_json();
    assert_eq!(status["transcription_ready"], false, "no URL yet: {status}");
}

/// A slow server that keeps count of the requests it's answering: (now, most so far, in total).
async fn start_counting_mock() -> (String, Arc<Mutex<(usize, usize, usize)>>) {
    let count: Arc<Mutex<(usize, usize, usize)>> = Arc::default();
    let seen = count.clone();
    let answer = move |_: axum::body::Bytes| {
        let seen = seen.clone();
        async move {
            {
                let mut c = seen.lock().unwrap();
                *c = (c.0 + 1, c.1.max(c.0 + 1), c.2 + 1);
            }
            tokio::time::sleep(std::time::Duration::from_millis(700)).await;
            seen.lock().unwrap().0 -= 1;
            Json(json!({ "text": "hello", "segments": [] }))
        }
    };
    let app = Router::new()
        .route("/v1/audio/transcriptions", post(answer))
        .layer(axum::extract::DefaultBodyLimit::disable());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (url, count)
}

#[tokio::test(flavor = "multi_thread")]
async fn bulk_transcription_sends_as_many_episodes_at_once_as_set() {
    let app = TestApp::new().await;
    let (url, count) = start_counting_mock().await;
    let user = app.user("listener").await;
    let audio = app.fixtures().serve("audio/tone.wav", Fixture::new("audio/wav", sine_wav()));
    let feed = (1..=8).fold(Feed::new(&format!("Batch {}", app.tag)), |f, n| {
        f.episode(Episode::new(n).enclosure(&format!("{audio}?n={n}")))
    });
    let pod = app.subscribe(&user, &app.feed("batch.xml", &feed), 8).await;
    let mut episodes = Vec::new();
    for n in 1..=8 {
        episodes.push(app.episode_id(&user, pod, &format!("Episode {n}")).await);
    }

    // Two batches share the limit.
    for (extra, ids, most) in [(json!({}), &episodes[..3], 1), (json!({ "transcription_at_once": 3 }), &episodes[3..], 3)] {
        save(&app, openai_settings(&url, extra)).await;
        *count.lock().unwrap() = (0, 0, 0);
        for batch in ids.chunks(2) {
            app.post("/api/data/bulk_transcribe_episodes")
                .key(&user)
                .json(&json!({ "user_id": user.id, "episode_ids": batch }))
                .send()
                .await
                .assert_ok();
        }
        let done = eventually("the batches finished", || async {
            let c = *count.lock().unwrap();
            (c.0 == 0 && c.2 == ids.len()).then_some(c)
        })
        .await;
        assert_eq!(done.1, most, "{done:?}");
    }
}
