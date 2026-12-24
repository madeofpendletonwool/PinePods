//! HTTP client + availability gating for the optional `pinepods-ai` sidecar (#726).
//!
//! The sidecar is optional: when `PINEPODS_AI_URL` is unset, or the service is unreachable, its
//! features (model pulls, sidecar transcription, local-LLM ad detection) are disabled.
//! Transcription can instead go to an OpenAI-compatible server (`services::transcription_openai`)
//! and ad detection to a remote LLM (`services::ad_detection_llm`), neither of which needs the
//! sidecar; [`transcription_active`] / [`ad_detection_active`] and their `_available` twins gate
//! them. `AiAvailability` holds a shared flag that a periodic health check updates, so handlers can
//! cheaply gate on it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};

use crate::services::ai_progress::AiProgress;
use crate::services::ai_settings::{self, AiRoute};

/// Shared, cheaply-cloneable availability flag for the AI sidecar.
#[derive(Clone)]
pub struct AiAvailability {
    available: Arc<AtomicBool>,
    enabled: Arc<AtomicBool>,
}

impl AiAvailability {
    pub fn new() -> Self {
        Self { available: Arc::new(AtomicBool::new(false)), enabled: Arc::new(AtomicBool::new(true)) }
    }

    /// Connected and turned on by an admin.
    pub fn is_available(&self) -> bool {
        self.is_connected() && self.is_enabled()
    }

    /// The admin switch (`AISettings.Enabled`).
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub fn set_enabled(&self, value: bool) {
        self.enabled.store(value, Ordering::Relaxed);
    }

    /// The sidecar answers its health check, whatever the admin switch says.
    pub fn is_connected(&self) -> bool {
        self.available.load(Ordering::Relaxed)
    }

    fn set(&self, value: bool) {
        self.available.store(value, Ordering::Relaxed);
    }
}

impl Default for AiAvailability {
    fn default() -> Self {
        Self::new()
    }
}

/// Work on `route` can run: an admin hasn't turned AI off, and either the remote backend has a URL
/// or the sidecar is configured.
async fn route_active(db_pool: &crate::database::DatabasePool, route: AiRoute) -> bool {
    route_configured(route, ai_base_url().is_some()) && ai_settings::ai_enabled(db_pool).await.unwrap_or(true)
}

fn route_configured(route: AiRoute, sidecar_url: bool) -> bool {
    match route {
        AiRoute::Remote => true,
        AiRoute::Sidecar => sidecar_url,
        AiRoute::Unconfigured => false,
    }
}

/// Requests for `route` can be accepted now: AI is on, and either the remote backend has a URL or
/// the sidecar answers its health check.
fn route_available(availability: &AiAvailability, route: AiRoute) -> bool {
    availability.is_enabled()
        && match route {
            AiRoute::Remote => true,
            AiRoute::Sidecar => availability.is_connected(),
            AiRoute::Unconfigured => false,
        }
}

/// Transcription can run (OpenAI-compatible server or sidecar). Background transcription gates on
/// this.
pub async fn transcription_active(db_pool: &crate::database::DatabasePool) -> bool {
    route_active(db_pool, ai_settings::asr_route(db_pool).await).await
}

/// Transcription requests can be accepted now.
pub async fn transcription_available(
    availability: &AiAvailability,
    db_pool: &crate::database::DatabasePool,
) -> bool {
    route_available(availability, ai_settings::asr_route(db_pool).await)
}

/// Ad detection can run (a remote/anthropic LLM called directly, or the sidecar's local LLM).
/// Background ad detection gates on this.
pub async fn ad_detection_active(db_pool: &crate::database::DatabasePool) -> bool {
    route_active(db_pool, ai_settings::ad_route(db_pool).await).await
}

/// Ad detection requests can be accepted now.
pub async fn ad_detection_available(
    availability: &AiAvailability,
    db_pool: &crate::database::DatabasePool,
) -> bool {
    route_available(availability, ai_settings::ad_route(db_pool).await)
}

/// The configured base URL of the sidecar, or `None` if the feature is off.
pub fn ai_base_url() -> Option<String> {
    match std::env::var("PINEPODS_AI_URL") {
        Ok(v) if !v.trim().is_empty() => Some(v.trim().trim_end_matches('/').to_string()),
        _ => None,
    }
}

/// Optional shared secret sent as `X-AI-Token` (matches the sidecar's `PINEPODS_AI_TOKEN`).
fn ai_token() -> Option<String> {
    std::env::var("PINEPODS_AI_TOKEN").ok().filter(|v| !v.is_empty())
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(600)) // transcription of a long episode can take a while
        .build()
        .unwrap_or_default()
}

/// One transcript segment as returned by the sidecar.
#[derive(Debug, Deserialize)]
pub struct AiSegment {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// The sidecar's `/transcribe` response.
#[derive(Debug, Deserialize)]
pub struct TranscribeResult {
    pub language: String,
    pub text: String,
    pub segments: Vec<AiSegment>,
    pub model: String,
    #[allow(dead_code)]
    pub duration: f64,
}

/// Which LLM backend ad detection uses, resolved from `AISettings`; sent per request to the
/// sidecar (so it stays stateless) for `local`, used directly for remote backends.
#[derive(Debug, Clone, Serialize)]
pub struct LlmSpec {
    pub backend: String, // "local" (bundled GGUF) | "remote" (OpenAI-compatible) | "anthropic"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
}

/// One detected ad time range (seconds).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AdSpan {
    pub start: f64,
    pub end: f64,
}

/// The sidecar's `/detect_ads` response.
#[derive(Debug, Deserialize)]
pub struct AdDetectResult {
    pub segments: Vec<AdSpan>,
}

/// The sidecar's `/models` listing.
#[derive(Debug, Default, Deserialize, Serialize)]
pub struct ModelsInfo {
    #[serde(default)]
    pub whisper: Vec<String>,
    #[serde(default)]
    pub llm_local: Vec<String>,
    #[serde(default)]
    pub llm_remote: Vec<String>,
    #[serde(default)]
    pub models_dir: String,
    #[serde(default)]
    pub disk: Option<DiskInfo>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct DiskInfo {
    pub total: u64,
    pub used: u64,
    pub free: u64,
}

/// A model-pull request forwarded to the sidecar's `/models/pull`.
#[derive(Debug, Clone, Serialize)]
pub struct PullSpec {
    pub kind: String, // "whisper" | "gguf" | "ollama"
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Probe the sidecar's `/health`. Returns false if unconfigured or unreachable.
pub async fn check_health() -> bool {
    let Some(base) = ai_base_url() else { return false };
    match client().get(format!("{}/health", base)).timeout(Duration::from_secs(5)).send().await {
        Ok(resp) => resp.status().is_success(),
        Err(e) => {
            debug!("AI sidecar health check failed: {}", e);
            false
        }
    }
}

// Error prefixes for a job the sidecar never finished, matched by [`is_interrupted`].
const UNREACHABLE: &str = "AI service unreachable";
const DROPPED: &str = "AI service connection dropped mid-job";
const CLOSED: &str = "AI service closed the stream before finishing";

/// Whether a job failed because the sidecar went away (restart, crash) rather than on its own.
pub fn is_interrupted(error: &str) -> bool {
    [UNREACHABLE, DROPPED, CLOSED].iter().any(|p| error.starts_with(p))
}

/// Run an automatic AI job, once more after a pause if the sidecar went away mid-job, so a
/// sidecar restart doesn't silently drop work nobody is watching.
pub async fn retry_if_interrupted<T, F, Fut>(mut job: F) -> Result<T, String>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, String>>,
{
    match job().await {
        Err(e) if is_interrupted(&e) => {
            warn!("AI job interrupted ({}); retrying in 2 minutes", e);
            tokio::time::sleep(Duration::from_secs(120)).await;
            job().await
        }
        result => result,
    }
}

/// POST `body` to `{base}{path}` and consume the sidecar's NDJSON stream, reporting it on
/// `progress` as `stage` and returning the final `result` line's JSON.
/// Shared by `/transcribe`, `/detect_ads`, and `/models/pull`. No overall timeout — long
/// jobs can take many minutes.
async fn post_ndjson(
    path: &str,
    body: serde_json::Value,
    stage: &str,
    progress: &AiProgress,
) -> Result<serde_json::Value, String> {
    let base = ai_base_url().ok_or_else(|| "AI service not configured".to_string())?;
    progress.stage(stage);
    let stream_client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;
    let mut req = stream_client.post(format!("{}{}", base, path)).json(&body);
    if let Some(token) = ai_token() {
        req = req.header("X-AI-Token", token);
    }
    let mut resp = req.send().await.map_err(|e| format!("{} ({})", UNREACHABLE, e))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("AI {} returned {}: {}", path, status, body));
    }

    // Parse newline-delimited JSON as chunks arrive.
    let mut buf: Vec<u8> = Vec::new();
    let mut result: Option<serde_json::Value> = None;
    while let Some(chunk) = resp.chunk().await.map_err(|e| {
        format!(
            "{} ({}) — the pinepods-ai container likely crashed, restarted, or ran out of memory \
             (OOM). Check its logs (docker logs pinepods-ai).",
            DROPPED, e
        )
    })? {
        buf.extend_from_slice(&chunk);
        while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let v: serde_json::Value = match serde_json::from_str(line) {
                Ok(v) => v,
                Err(_) => continue, // ignore partial/garbage lines defensively
            };
            match v.get("type").and_then(|t| t.as_str()) {
                Some("progress") => match v.get("status").and_then(|s| s.as_str()) {
                    Some("queued") => progress.stage("Waiting for another AI job"),
                    Some("loading") => progress.stage("Loading model"),
                    _ => {
                        progress.stage(stage);
                        if let Some(p) = v.get("progress").and_then(|p| p.as_f64()) {
                            progress.fraction(p);
                        }
                    }
                },
                Some("error") => {
                    return Err(v.get("error").and_then(|e| e.as_str()).unwrap_or("AI error").to_string());
                }
                Some("result") => {
                    result = Some(v);
                }
                _ => {}
            }
        }
    }
    result.ok_or_else(|| {
        format!(
            "{} — it likely crashed, restarted, or ran out of memory (OOM). Check the pinepods-ai \
             container logs (docker logs pinepods-ai).",
            CLOSED
        )
    })
}

/// Request a transcription of a locally-downloaded file. `file_path` must be a path the sidecar
/// can read (it shares the downloads mount). `model` overrides the sidecar's default whisper model
/// (None uses its configured default).
pub async fn transcribe(
    file_path: &str,
    language: Option<&str>,
    model: Option<&str>,
    progress: &AiProgress,
) -> Result<TranscribeResult, String> {
    let body = serde_json::json!({ "file_path": file_path, "language": language, "model": model });
    let v = post_ndjson("/transcribe", body, "Transcribing", progress).await?;
    serde_json::from_value::<TranscribeResult>(v).map_err(|e| format!("Failed to parse AI result: {}", e))
}

/// Detect ad/sponsor spans in an already-generated transcript. `segments` are the stored
/// `{start,end,text}` timings; `llm` selects the backend (resolved from `AISettings`).
pub async fn detect_ads(
    segments: &[AiSegment],
    language: Option<&str>,
    llm: &LlmSpec,
    progress: &AiProgress,
) -> Result<AdDetectResult, String> {
    let seg_json: Vec<serde_json::Value> = segments
        .iter()
        .map(|s| serde_json::json!({ "start": s.start, "end": s.end, "text": s.text }))
        .collect();
    let body = serde_json::json!({ "segments": seg_json, "language": language, "llm": llm });
    let v = post_ndjson("/detect_ads", body, "Detecting ads", progress).await?;
    serde_json::from_value::<AdDetectResult>(v).map_err(|e| format!("Failed to parse AI ad result: {}", e))
}

/// Pull a model into the sidecar's models volume, reporting on `progress`.
pub async fn pull_model(spec: &PullSpec, progress: &AiProgress) -> Result<(), String> {
    let body = serde_json::to_value(spec).map_err(|e| e.to_string())?;
    post_ndjson("/models/pull", body, &format!("Pulling {}", spec.model), progress).await.map(|_| ())
}

/// List the models the sidecar has installed (and, when `remote_url` is given, those an
/// external OpenAI-compatible / Ollama endpoint exposes).
pub async fn list_models(remote_url: Option<&str>) -> Result<ModelsInfo, String> {
    let base = ai_base_url().ok_or_else(|| "AI service not configured".to_string())?;
    let mut req = client().get(format!("{}/models", base)).timeout(Duration::from_secs(15));
    if let Some(url) = remote_url {
        req = req.query(&[("remote_url", url)]);
    }
    if let Some(token) = ai_token() {
        req = req.header("X-AI-Token", token);
    }
    let resp = req.send().await.map_err(|e| format!("AI request failed: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("AI /models returned {}", resp.status()));
    }
    resp.json::<ModelsInfo>().await.map_err(|e| format!("Failed to parse models list: {}", e))
}

/// Spawn a background loop that keeps `availability` in sync with the sidecar's health.
/// No-op logging churn: only transitions are logged.
pub fn spawn_health_monitor(availability: AiAvailability) {
    if ai_base_url().is_none() {
        info!("AI sidecar not configured (PINEPODS_AI_URL unset); only remote AI backends can be used");
        return;
    }
    tokio::spawn(async move {
        let mut last: Option<bool> = None;
        loop {
            let ok = check_health().await;
            if last != Some(ok) {
                if ok {
                    info!("AI sidecar is available");
                } else {
                    warn!("AI sidecar is unavailable");
                }
                last = Some(ok);
            }
            availability.set(ok);
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_backends_run_without_a_sidecar_url() {
        assert!(route_configured(AiRoute::Remote, false));
        assert!(!route_configured(AiRoute::Sidecar, false));
        assert!(route_configured(AiRoute::Sidecar, true));
        assert!(!route_configured(AiRoute::Unconfigured, true));
    }
}
