//! Stands in for the `pinepods-ai` sidecar: `/health`, `/transcribe`, `/detect_ads`, `/chat`, `/models`
//! and `/models/pull`, speaking its real NDJSON protocol over a real socket. One per test
//! process, because the server finds it through `PINEPODS_AI_URL`.
//!
//! Tests pick the outcome through what the sidecar sees. Audio starting with [`AUDIO_ERROR`]
//! reports a failure, [`AUDIO_CRASH`] drops the stream mid-job, audio starting with
//! [`AUDIO_QUEUED`] and an LLM model named [`MODEL_QUEUED`] report that another job holds the
//! model first, and an LLM model named [`MODEL_WHOLE_EPISODE`] claims the whole episode is an ad.
//! Models used in a test are made "installed" with [`install`], so `/health` lists them.

use std::sync::{Arc, Mutex};

use axum::{
    body::{Body, Bytes},
    extract::State,
    http::{HeaderMap, StatusCode},
    response::Response,
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};

pub const AUDIO_ERROR: &[u8] = b"AI-ERROR";
pub const AUDIO_CRASH: &[u8] = b"AI-CRASH";
pub const AUDIO_QUEUED: &[u8] = b"AI-QUEUED";
pub const MODEL_WHOLE_EPISODE: &str = "whole-episode-model";
pub const MODEL_QUEUED: &str = "queued-model";
pub const SPONSOR_LINE: &str = "this episode is sponsored by";

#[derive(Clone, Debug)]
pub struct AiRequest {
    pub path: String,
    pub body: Value,
    pub token: Option<String>,
    /// For `/transcribe`: the file the server pointed at, read when the request arrived.
    pub audio: Option<Vec<u8>>,
}

#[derive(Clone)]
pub struct MockAi {
    pub base_url: String,
    log: Arc<Mutex<Vec<AiRequest>>>,
}

impl MockAi {
    pub fn start() -> MockAi {
        let log: Arc<Mutex<Vec<AiRequest>>> = Arc::default();
        let (tx, rx) = std::sync::mpsc::channel();
        let state = log.clone();
        std::thread::Builder::new()
            .name("mock-ai".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .unwrap();
                rt.block_on(async move {
                    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                    tx.send(listener.local_addr().unwrap()).unwrap();
                    let app = Router::new()
                        .route("/health", get(|| async {
                            Json(json!({
                                "status": "ok",
                                "features": ["chat"],
                                "llm_local": installed().lock().unwrap().clone(),
                                "llm_n_ctx": 8192,
                            }))
                        }))
                        .route("/models", get(models))
                        .route("/transcribe", post(transcribe))
                        .route("/detect_ads", post(detect_ads))
                        .route("/chat", post(chat))
                        .route("/models/pull", post(pull))
                        .with_state(state);
                    axum::serve(listener, app).await.unwrap();
                });
            })
            .unwrap();
        let addr = rx.recv().expect("mock AI failed to start");
        MockAi { base_url: format!("http://{addr}"), log }
    }

    pub fn requests(&self, path: &str) -> Vec<AiRequest> {
        self.log.lock().unwrap().iter().filter(|r| r.path == path).cloned().collect()
    }
}

/// Local models that can chat: one that answers, one that never gets to it, one that dies.
pub const MODEL_CHAT: &str = "chat-model.gguf";
pub const MODEL_CHAT_SLOW: &str = "chat-slow.gguf";
pub const MODEL_CHAT_CRASH: &str = "chat-crash.gguf";

/// Models the stub sidecar reports as installed in its `/health`.
fn installed() -> &'static Mutex<Vec<String>> {
    static INSTALLED: std::sync::OnceLock<Mutex<Vec<String>>> = std::sync::OnceLock::new();
    INSTALLED.get_or_init(|| {
        Mutex::new(vec![
            MODEL_CHAT, MODEL_CHAT_SLOW, MODEL_CHAT_CRASH, MODEL_WHOLE_EPISODE, MODEL_QUEUED, "llm",
        ]
        .into_iter()
        .map(str::to_string)
        .collect())
    })
}

/// Report `model` as installed by the sidecar from now on.
pub fn install(model: &str) {
    let mut list = installed().lock().unwrap();
    if !list.iter().any(|m| m == model) {
        list.push(model.to_string());
    }
}

type Log = State<Arc<Mutex<Vec<AiRequest>>>>;

fn record(log: &Log, path: &str, headers: &HeaderMap, body: Value, audio: Option<Vec<u8>>) {
    let token = headers.get("x-ai-token").and_then(|v| v.to_str().ok()).map(str::to_string);
    log.0.lock().unwrap().push(AiRequest { path: path.to_string(), body, token, audio });
}

fn ndjson(lines: Vec<Value>) -> Response {
    let mut text = String::new();
    for line in lines {
        text.push_str(&line.to_string());
        text.push('\n');
    }
    Response::builder()
        .status(StatusCode::OK)
        .header("Content-Type", "application/x-ndjson")
        .body(Body::from(Bytes::from(text)))
        .unwrap()
}

async fn chat(log: Log, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    record(&log, "/chat", &headers, body.clone(), None);
    let text = |i: usize| body["messages"][i]["content"].as_str().unwrap_or_default();
    let model = body["llm"]["model"].as_str();
    let reply = match model {
        Some(MODEL_CHAT_SLOW) => {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            return ndjson(vec![]);
        }
        Some(MODEL_CHAT_CRASH) => return ndjson(vec![json!({ "type": "progress", "progress": 0.1, "status": "reading" })]),
        // Claims the whole window it was shown is one ad.
        Some(MODEL_WHOLE_EPISODE) => {
            let numbers: Vec<i64> = text(1)
                .lines()
                .filter_map(|l| l.split_once(':')?.0.trim().parse().ok())
                .collect();
            let (first, last) = (numbers.first().copied().unwrap_or(0), numbers.last().copied().unwrap_or(0));
            format!("{{\"ads\": [{{\"start_index\": {first}, \"end_index\": {last}}}]}}")
        }
        _ => chat_reply(text(0), text(1)),
    };
    let mut lines = Vec::new();
    if model == Some(MODEL_QUEUED) {
        lines.push(json!({ "type": "progress", "progress": 0.0, "status": "queued" }));
    }
    lines.push(json!({ "type": "progress", "progress": 0.1, "status": "reading" }));
    lines.push(json!({ "type": "result", "text": reply, "truncated": false }));
    ndjson(lines)
}

/// What the stub model says. Asked for search terms, it offers "levain". Asked a question, it
/// cites every line with "sourdough" or "levain", plus a line that doesn't exist. Asked for a
/// summary, it uses the first line. Asked for chapters, it starts one at every line that says
/// "chapter" (and one at a line that doesn't exist).
/// Asked to check answers, it turns down those about rye.
pub fn chat_reply(system: &str, user: &str) -> String {
    if system.contains("advertisements and sponsor reads") {
        let ads: Vec<Value> = user
            .lines()
            .filter(|l| l.contains(SPONSOR_LINE))
            .filter_map(|l| l.split(':').next()?.trim().parse::<i64>().ok())
            .map(|n| json!({ "start_index": n, "end_index": n }))
            .collect();
        return format!("Here you go: {}", json!({ "ads": ads }));
    }
    let numbered: Vec<(i64, &str)> = user
        .lines()
        .filter_map(|l| l.strip_prefix('[')?.split_once("] "))
        .filter_map(|(n, text)| Some((n.parse().ok()?, text)))
        .collect();
    let reply = if system.contains("search terms") {
        let follow_up = user.contains("Earlier conversation");
        json!({ "question": if follow_up { "What feeds the sourdough starter?" } else { "changed" }, "terms": ["levain"] })
    } else if system.contains("answer a listener's question") {
        let mut claims: Vec<Value> = numbered
            .iter()
            .filter(|(_, text)| text.contains("sourdough") || text.contains("levain"))
            .map(|(n, text)| json!({ "text": format!("It says: {text}"), "sources": [n, 999] }))
            .collect();
        if !claims.is_empty() {
            claims.push(json!({ "text": "Everybody knows this.", "sources": [999] }));
        }
        json!({ "answer": claims })
    } else if system.contains("divide a podcast episode into chapters") {
        let mut chapters: Vec<Value> = numbered
            .iter()
            .filter_map(|(n, text)| {
                let title: Vec<&str> = text.split_once("chapter ")?.1.split(['.', ' ']).take(1).collect();
                Some(json!({ "title": title[0], "line": n }))
            })
            .collect();
        chapters.push(json!({ "title": "Made up", "line": 9999 }));
        json!({ "chapters": chapters })
    } else if system.contains("shorten the table of contents") {
        let kept: Vec<Value> = numbered.iter().take(3).map(|(n, _)| json!({ "title": format!("Kept {n}"), "line": n })).collect();
        json!({ "chapters": kept })
    } else if system.contains("stopped in the middle of a podcast episode") {
        let (n, text) = numbered.last().copied().unwrap_or((1, "nothing"));
        json!({ "earlier": "It began.", "recent": format!("Last: {text}"), "moments": [{ "text": "Go back", "line": n }, { "text": "made up", "line": 9999 }] })
    } else if system.contains("may be shown") {
        // Whatever is said about rye is off.
        let matches: Vec<&str> =
            user.lines().filter(|l| l.starts_with("Answer ")).map(|l| if l.contains("rye") { "off" } else { "good" }).collect();
        json!({ "matches": matches })
    } else {
        let (n, text) = numbered.first().copied().unwrap_or((1, "nothing"));
        json!({ "summary": format!("About: {text}"), "points": [{ "text": text, "line": n }, { "text": "made up", "line": 9999 }] })
    };
    format!("Here you go: {reply}")
}

async fn transcribe(log: Log, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let audio = body["file_path"].as_str().and_then(|p| std::fs::read(p).ok());
    record(&log, "/transcribe", &headers, body.clone(), audio.clone());
    let audio = audio.unwrap_or_default();

    if audio.starts_with(AUDIO_ERROR) {
        return ndjson(vec![json!({ "type": "error", "error": "whisper could not decode the file" })]);
    }
    if audio.starts_with(AUDIO_CRASH) {
        return ndjson(vec![json!({ "type": "progress", "progress": 0.5 })]);
    }
    let segments = json!([
        { "start": 0.0, "end": 10.0, "text": "welcome to the show" },
        { "start": 10.0, "end": 20.0, "text": SPONSOR_LINE },
        { "start": 20.0, "end": 30.0, "text": "back to the conversation" },
    ]);
    let mut lines = Vec::new();
    if audio.starts_with(AUDIO_QUEUED) {
        lines.push(json!({ "type": "progress", "progress": 0.0, "status": "queued" }));
    }
    lines.push(json!({ "type": "progress", "progress": 0.5 }));
    lines.push(json!({
        "type": "result",
        "language": "en",
        "text": format!("welcome to the show {SPONSOR_LINE} back to the conversation"),
        "segments": segments,
        "model": body["model"].as_str().unwrap_or("base"),
        "duration": 30.0,
    }));
    ndjson(lines)
}

async fn detect_ads(log: Log, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    record(&log, "/detect_ads", &headers, body.clone(), None);
    let segments = body["segments"].as_array().cloned().unwrap_or_default();
    let spans: Vec<Value> = if body["llm"]["model"] == MODEL_WHOLE_EPISODE {
        vec![json!({ "start": 0.0, "end": segments.last().map_or(0.0, |s| s["end"].as_f64().unwrap()) })]
    } else {
        segments
            .iter()
            .filter(|s| s["text"].as_str().is_some_and(|t| t.contains(SPONSOR_LINE)))
            .map(|s| json!({ "start": s["start"], "end": s["end"] }))
            .collect()
    };
    let mut lines = Vec::new();
    if body["llm"]["model"] == MODEL_QUEUED {
        lines.push(json!({ "type": "progress", "progress": 0.0, "status": "queued" }));
    }
    lines.push(json!({ "type": "progress", "progress": 1.0 }));
    lines.push(json!({ "type": "result", "segments": spans }));
    ndjson(lines)
}

async fn models(log: Log, headers: HeaderMap) -> Json<Value> {
    record(&log, "/models", &headers, Value::Null, None);
    Json(json!({
        "whisper": ["base"],
        "llm_local": ["local.gguf"],
        "llm_remote": [],
        "models_dir": "/models",
        "disk": { "total": 100, "used": 40, "free": 60 },
    }))
}

async fn pull(log: Log, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    record(&log, "/models/pull", &headers, body, None);
    ndjson(vec![
        json!({ "type": "progress", "progress": 0.5 }),
        json!({ "type": "result", "status": "done" }),
    ])
}
