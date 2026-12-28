//! The ad detection prompt and reply handling: the definition of an ad, the numbered transcript
//! windows, and turning the model's reply into ad spans. The chats run through the shared
//! [`LanguageModel`] (a remote OpenAI-compatible or Anthropic endpoint, or the sidecar's local
//! model), so the prompt exists once here and works with every backend.
//!
//! The remote HTTP helpers below (`chat_request`, `send_chat`, `private_chat`) are shared with
//! `language_model`.

use std::time::Duration;

use serde_json::{json, Value};
use tracing::{info, warn};

use crate::services::ai_client::{AdDetectResult, AdSpan, AiSegment, LlmSpec};
use crate::services::language_model::{estimate_tokens, LanguageModel, ModelError};

pub const AD_SYSTEM_PROMPT: &str = "You are an expert at detecting advertisements and sponsor reads in podcast \
transcripts. Ads include host-read sponsor spots, promo codes, 'this episode is \
brought to you by', dynamically inserted ads, promos for other podcasts or shows, \
and calls to visit a sponsor's site. Episodes often open with one or more ads before \
the show itself starts, so the first segments can be ads with no lead-in. Normal show \
content, listener mail, and self-promotion of the show's own membership are NOT ads \
unless they are a paid sponsor read. Be precise about boundaries.";

/// The task the model is given about a window; the numbered lines follow it.
pub const AD_INSTRUCTION: &str = "Below are numbered podcast transcript segments as `index: [start-end] text`.\n\
Identify contiguous runs of segments that are advertisements or sponsor reads.\n\
Respond with ONLY JSON: {\"ads\": [{\"start_index\": N, \"end_index\": M}]} where each \
object is one contiguous ad spanning segment indices N..M inclusive. If there are \
no ads, respond {\"ads\": []}.";
/// Room left in a prompt beyond the instructions and the transcript lines.
const PROMPT_MARGIN_TOKENS: usize = 60;
const WINDOW_OVERLAP: usize = 10;
/// Ad spans closer than this (seconds) are merged.
const MERGE_GAP: f64 = 5.0;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(300);
const ERROR_BODY_LIMIT: usize = 200;

/// What the model is told for one detection run: the ad definition (system prompt) and the task
/// instruction; the numbered transcript lines follow the instruction, so it stays fixed.
#[derive(Debug, Clone, PartialEq)]
pub struct AdPrompts {
    pub system: String,
    pub instruction: String,
}

impl AdPrompts {
    /// Non-empty `system` / `instruction` replace the built-in text; a non-empty `podcast` adds
    /// rules for that podcast to the system prompt.
    pub fn new(system: Option<&str>, instruction: Option<&str>, podcast: Option<&str>) -> Self {
        let non_empty = |s: &&str| !s.trim().is_empty();
        let mut system = match system.filter(non_empty) {
            Some(s) => s.trim().to_string(),
            None => AD_SYSTEM_PROMPT.to_string(),
        };
        if let Some(extra) = podcast.filter(non_empty) {
            system.push_str("\n\nAdditional rules for this podcast:\n");
            system.push_str(extra.trim());
        }
        let instruction = match instruction.filter(non_empty) {
            Some(s) => s.trim().to_string(),
            None => AD_INSTRUCTION.to_string(),
        };
        Self { system, instruction }
    }
}

impl Default for AdPrompts {
    fn default() -> Self {
        Self::new(None, None, None)
    }
}

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}

/// `AI_LLM_MAX_TOKENS`, as for the sidecar.
#[cfg(test)]
fn max_tokens() -> usize {
    env_usize("AI_LLM_MAX_TOKENS", 1024)
}

/// `AI_LLM_MAX_RETRIES`, as for the sidecar: attempts on 429/5xx before giving up.
fn max_retries() -> usize {
    env_usize("AI_LLM_MAX_RETRIES", 4).max(1)
}

/// Detect ad spans in a transcript with `model`. Transcript windows are sized to the model's
/// prompt budget; `on_progress` gets a 0.0–1.0 fraction after each window.
pub async fn detect_ads(
    model: &LanguageModel,
    segments: &[AiSegment],
    prompts: &AdPrompts,
    mut on_progress: impl FnMut(f64),
) -> Result<AdDetectResult, String> {
    if segments.is_empty() {
        return Ok(AdDetectResult { segments: Vec::new() });
    }
    let started = std::time::Instant::now();
    let overhead = estimate_tokens(&prompts.system) + estimate_tokens(&prompts.instruction) + PROMPT_MARGIN_TOKENS;
    let budget = model.prompt_tokens.saturating_sub(overhead).max(200);
    let windows = chunk_segments(segments, budget, WINDOW_OVERLAP);
    let schema = reply_schema();
    let mut spans = Vec::new();
    let mut parsed = 0usize;
    for (i, &(lo, hi)) in windows.iter().enumerate() {
        let user = window_prompt(segments, lo, hi, &prompts.instruction);
        let raw = model.chat(None, &prompts.system, &user, &schema, |_| {}).await.map_err(|e| match e {
            ModelError::Unreachable => "The language model could not be reached.".to_string(),
            ModelError::Timeout => "The language model did not answer in time.".to_string(),
            ModelError::TooLong => "The transcript does not fit the language model's context.".to_string(),
            ModelError::Refused(status) => format!("The language model refused the request (HTTP {}).", status),
            ModelError::Failed => "The language model gave no usable answer.".to_string(),
        })?;
        match extract_json(&raw) {
            Some(v) => {
                parsed += 1;
                spans.extend(window_spans(segments, lo, hi, Some(&v)));
            }
            None => warn!("Ad detection: the reply was not JSON (window {}/{})", i + 1, windows.len()),
        }
        on_progress((i + 1) as f64 / windows.len() as f64);
    }
    if parsed == 0 {
        return Err("The language model's reply was not the expected JSON - check the ad prompt.".to_string());
    }
    let merged = merge_spans(spans, MERGE_GAP);
    info!(
        "Ad detection: {} ad span(s) over {} segments in {:.1}s",
        merged.len(),
        segments.len(),
        started.elapsed().as_secs_f64()
    );
    Ok(AdDetectResult { segments: merged })
}

/// The JSON shape a reply must have; local models are held to it by a grammar.
fn reply_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "ads": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": { "start_index": { "type": "integer" }, "end_index": { "type": "integer" } },
                    "required": ["start_index", "end_index"]
                }
            }
        },
        "required": ["ads"]
    })
}

/// The line a segment has in the prompt.
fn segment_line(segments: &[AiSegment], i: usize) -> String {
    let s = &segments[i];
    format!("{}: [{:.0}-{:.0}] {}", i, s.start, s.end, s.text)
}

/// Split segments into `[lo, hi)` windows of about `budget` tokens, overlapping by `overlap`
/// segments so an ad straddling a window boundary is still seen whole. A single segment longer
/// than the budget is a window of its own.
fn chunk_segments(segments: &[AiSegment], budget: usize, overlap: usize) -> Vec<(usize, usize)> {
    let mut windows = Vec::new();
    let n = segments.len();
    let mut i = 0;
    while i < n {
        let (mut tokens, mut j) = (0, i);
        while j < n {
            let line = estimate_tokens(&segment_line(segments, j));
            if j > i && tokens + line > budget {
                break;
            }
            tokens += line;
            j += 1;
        }
        windows.push((i, j));
        if j >= n {
            break;
        }
        i = (i + 1).max(j.saturating_sub(overlap));
    }
    windows
}

fn window_prompt(segments: &[AiSegment], lo: usize, hi: usize, instruction: &str) -> String {
    let lines: Vec<String> = (lo..hi).map(|i| segment_line(segments, i)).collect();
    format!("{}\n\n{}", instruction.trim(), lines.join("\n"))
}

/// Best-effort parse of an LLM reply into JSON, tolerating prose around it and a leading
/// `<think>…</think>` block from reasoning models.
pub(crate) fn extract_json(text: &str) -> Option<Value> {
    let mut text = text.trim();
    if let Some(end) = text.find("</think>") {
        text = text[end + "</think>".len()..].trim();
    }
    if let Ok(v) = serde_json::from_str(text) {
        return Some(v);
    }
    let between = |open: char, close: char| {
        let start = text.find(open)?;
        let end = text.rfind(close).filter(|&end| end > start)?;
        Some(&text[start..=end])
    };
    serde_json::from_str(between('{', '}').or_else(|| between('[', ']'))?).ok()
}

/// A segment index from the reply: a number, or a string holding one.
pub(crate) fn as_index(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f.trunc() as i64)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// The time ranges of the ads a reply names within the window `[lo, hi)`.
fn window_spans(segments: &[AiSegment], lo: usize, hi: usize, parsed: Option<&Value>) -> Vec<(f64, f64)> {
    let ads = match parsed {
        Some(Value::Object(o)) => o.get("ads"),
        other => other,
    };
    let Some(Value::Array(ads)) = ads else { return Vec::new() };
    let (lo, last) = (lo as i64, hi as i64 - 1);
    ads.iter()
        .filter_map(|a| {
            let (si, ei) = (as_index(a.get("start_index")?)?, as_index(a.get("end_index")?)?);
            let (si, ei) = (lo.max(si.min(ei)), last.min(si.max(ei)));
            (lo <= si && si <= ei && ei <= last).then(|| (segments[si as usize].start, segments[ei as usize].end))
        })
        .collect()
}

/// Sort and merge overlapping or near-adjacent (within `gap` seconds) ranges.
fn merge_spans(mut spans: Vec<(f64, f64)>, gap: f64) -> Vec<AdSpan> {
    spans.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mut merged: Vec<(f64, f64)> = Vec::new();
    for (start, end) in spans {
        match merged.last_mut() {
            Some(last) if start <= last.1 + gap => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    let round = |v: f64| (v * 1000.0).round() / 1000.0;
    merged.into_iter().map(|(s, e)| AdSpan { start: round(s), end: round(e) }).collect()
}

/// The endpoint and payload for one chat request.
fn chat_request(llm: &LlmSpec, system: &str, user: &str, max_tokens: usize) -> Result<(String, Value), String> {
    let base = llm
        .url
        .as_deref()
        .map(|u| u.trim().trim_end_matches('/'))
        .filter(|u| !u.is_empty())
        .ok_or_else(|| format!("{} LLM requires a url", llm.backend))?;
    let model = llm.model.clone().unwrap_or_default();
    match llm.backend.as_str() {
        "remote" => {
            let url = if base.ends_with("/chat/completions") {
                base.to_string()
            } else {
                format!("{}/chat/completions", base)
            };
            let mut payload = json!({
                "model": model,
                "messages": [{ "role": "system", "content": system }, { "role": "user", "content": user }],
                "temperature": 0.1,
            });
            // OpenAI's reasoning models reject max_tokens; other compatible servers may not know the
            // newer name.
            let tokens = if is_openai_chat(&url) { "max_completion_tokens" } else { "max_tokens" };
            payload[tokens] = json!(max_tokens);
            Ok((url, payload))
        }
        "anthropic" => {
            let url = if base.ends_with("/messages") {
                base.to_string()
            } else if base.ends_with("/v1") {
                format!("{}/messages", base)
            } else {
                format!("{}/v1/messages", base)
            };
            let payload = json!({
                "model": model,
                "max_tokens": max_tokens,
                "temperature": 0.1,
                "system": system,
                "messages": [{ "role": "user", "content": user }],
            });
            Ok((url, payload))
        }
        other => Err(format!("LLM backend '{}' is not a remote backend", other)),
    }
}

/// OpenAI's own Chat Completions endpoint, not another OpenAI-compatible server.
fn is_openai_chat(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| {
        u.scheme() == "https"
            && u.host_str() == Some("api.openai.com")
            && u.port_or_known_default() == Some(443)
            && u.path() == "/v1/chat/completions"
    })
}

/// OpenAI's 400 for a model that only accepts the default temperature.
fn rejected_temperature(status: u16, body: &str) -> bool {
    if status != 400 {
        return false;
    }
    let Ok(body) = serde_json::from_str::<Value>(body) else { return false };
    let error = &body["error"];
    error["param"] == "temperature"
        && matches!(error["code"].as_str(), Some("unsupported_value" | "unsupported_parameter"))
}

/// The reply text of a chat response.
fn reply_text(backend: &str, data: &Value) -> Result<String, String> {
    if backend == "anthropic" {
        let blocks = data.get("content").and_then(Value::as_array);
        return Ok(blocks
            .into_iter()
            .flatten()
            .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect());
    }
    data.pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("LLM response has no choices[0].message.content: {}", truncate(&data.to_string())))
}

/// Why a [`private_chat`] failed. Holds nothing the endpoint said, which could repeat the prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatFailure {
    /// The endpoint can't be reached.
    Unreachable,
    /// It's still busy with its answer.
    Timeout,
    /// It answered with this status.
    Status(u16),
    /// Its answer couldn't be read.
    BadReply,
}

/// One chat whose content must not reach the logs: neither the prompt nor anything the endpoint
/// says about it is logged or returned in an error.
pub async fn private_chat(llm: &LlmSpec, system: &str, user: &str, max_tokens: usize) -> Result<String, ChatFailure> {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(REQUEST_TIMEOUT)
        .build()
        .map_err(|_| ChatFailure::Unreachable)?;
    let tokens = env_usize("AI_LLM_MAX_TOKENS", max_tokens);
    let (url, payload) = chat_request(llm, system, user, tokens).map_err(|_| ChatFailure::Unreachable)?;
    let data = send_chat(&client, llm, &url, payload, is_openai_chat(&url), true).await.map_err(|e| match e {
        LlmError::Rejected { status, .. } => ChatFailure::Status(status),
        LlmError::Busy { status, .. } => ChatFailure::Status(status),
        LlmError::Unreachable(_) => ChatFailure::Unreachable,
        LlmError::Timeout(_) => ChatFailure::Timeout,
        LlmError::Failed(_) => ChatFailure::BadReply,
    })?;
    match reply_text(&llm.backend, &data) {
        Ok(text) if !text.trim().is_empty() => Ok(text),
        _ => Err(ChatFailure::BadReply),
    }
}

/// Post one chat request. `openai` is OpenAI's own endpoint, which may refuse the temperature, as
/// may newer models behind the Anthropic API. `private` keeps what the endpoint says out of the log.
async fn send_chat(
    client: &reqwest::Client,
    llm: &LlmSpec,
    url: &str,
    mut payload: Value,
    openai: bool,
    private: bool,
) -> Result<Value, LlmError> {
    let request = |payload: &Value| {
        let mut req = client.post(url).json(payload);
        if let Some(key) = llm.api_key.as_deref().filter(|k| !k.is_empty()) {
            req = req.bearer_auth(key);
            if llm.backend == "anthropic" {
                req = req.header("x-api-key", key); // z.ai accepts either
            }
        }
        if llm.backend == "anthropic" {
            req = req.header("anthropic-version", "2023-06-01");
        }
        req
    };
    let refused = |status: u16, body: &str| {
        openai && rejected_temperature(status, body)
            || llm.backend == "anthropic" && status == 400 && body.contains("temperature")
    };
    match post_with_retry(request(&payload), url, private).await {
        // Some models accept only their default temperature: ask once more without it.
        Err(LlmError::Rejected { status, body, .. }) if refused(status, &body) => {
            info!("{} does not accept temperature 0.1 for this model; retrying without it", url);
            if let Some(fields) = payload.as_object_mut() {
                fields.remove("temperature");
            }
            post_with_retry(request(&payload), url, private).await
        }
        other => other,
    }
}

/// Why a request to the LLM failed.
enum LlmError {
    /// The endpoint answered with a status that retrying won't change.
    Rejected { status: u16, body: String, message: String },
    /// It kept answering 429 or 5xx.
    Busy { status: u16, message: String },
    Unreachable(String),
    /// It took the request and didn't answer in time.
    Timeout(String),
    Failed(String),
}

impl LlmError {
    fn into_message(self) -> String {
        match self {
            LlmError::Rejected { message, .. }
            | LlmError::Busy { message, .. }
            | LlmError::Unreachable(message)
            | LlmError::Timeout(message)
            | LlmError::Failed(message) => message,
        }
    }
}

/// Seconds to wait before retry `attempt` (0-based): `Retry-After` when it is a number, else
/// exponential backoff; at most 30 s.
fn retry_wait(retry_after: Option<&str>, attempt: u32) -> Duration {
    let secs = retry_after
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|s| s.is_finite() && *s >= 0.0)
        .unwrap_or_else(|| 2f64.powi(attempt as i32));
    Duration::from_secs_f64(secs.min(30.0))
}

/// Send `req`, retrying on 429/5xx with backoff; returns the JSON body.
async fn post_with_retry(req: reqwest::RequestBuilder, url: &str, private: bool) -> Result<Value, LlmError> {
    let attempts = max_retries();
    let mut last_status = String::new();
    let mut last_code = 0;
    for attempt in 0..attempts {
        let req = req.try_clone().ok_or_else(|| LlmError::Failed("LLM request can't be retried".to_string()))?;
        let resp = req
            .send()
            .await
            .map_err(|e| {
                let kind = if e.is_timeout() && !e.is_connect() { LlmError::Timeout } else { LlmError::Unreachable };
                kind(format!("LLM endpoint unreachable at {} ({})", url, e))
            })?;
        let status = resp.status();
        let retry_after = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).map(str::to_string);
        let body = resp
            .text()
            .await
            .map_err(|e| LlmError::Failed(format!("reading the LLM response from {}: {}", url, e)))?;
        if status.as_u16() == 429 || status.is_server_error() {
            last_code = status.as_u16();
            last_status = if private { status.to_string() } else { format!("{}: {}", status, truncate(body.trim())) };
            if attempt + 1 == attempts {
                break;
            }
            let wait = retry_wait(retry_after.as_deref(), attempt as u32);
            warn!(
                "LLM endpoint {}; retrying in {:.1}s (attempt {}/{})",
                last_status,
                wait.as_secs_f64(),
                attempt + 1,
                attempts
            );
            tokio::time::sleep(wait).await;
            continue;
        }
        if !status.is_success() {
            let message = format!("{} returned {}: {}", url, status, truncate(body.trim()));
            return Err(LlmError::Rejected { status: status.as_u16(), body, message });
        }
        return serde_json::from_str(&body).map_err(|e| {
            LlmError::Failed(format!("LLM response from {} is not JSON ({}): {}", url, e, truncate(body.trim())))
        });
    }
    let message = format!(
        "LLM endpoint rate-limited/unavailable after {} attempts ({}). Check your provider's \
         balance/plan/rate limits or try a lighter model.",
        attempts, last_status
    );
    Err(LlmError::Busy { status: last_code, message })
}

fn truncate(text: &str) -> String {
    match text.char_indices().nth(ERROR_BODY_LIMIT) {
        Some((i, _)) => format!("{}…", &text[..i]),
        None => text.to_string(),
    }
}

/// Model names a remote endpoint offers: Ollama's `/api/tags`, else OpenAI-compatible `/models` or
/// `/v1/models`. Empty when none answers.
pub async fn list_remote_models(url: &str) -> Vec<String> {
    let Ok(client) = reqwest::Client::builder().timeout(Duration::from_secs(10)).build() else {
        return Vec::new();
    };
    let base = url.trim().trim_end_matches('/');
    let root = base.rfind("/v1").map_or(base, |i| &base[..i]);
    let get = |url: String| {
        let client = client.clone();
        async move {
            let resp = client.get(url).send().await.ok().filter(|r| r.status().is_success())?;
            resp.json::<Value>().await.ok()
        }
    };
    let names = |v: &Value, list: &str, key: &str| -> Vec<String> {
        v.get(list)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|m| m.get(key).and_then(Value::as_str).map(str::to_string))
            .collect()
    };
    if let Some(v) = get(format!("{}/api/tags", root)).await {
        return names(&v, "models", "name");
    }
    for suffix in ["/models", "/v1/models"] {
        if let Some(v) = get(format!("{}{}", base, suffix)).await {
            return names(&v, "data", "id");
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(start: f64, end: f64, text: &str) -> AiSegment {
        AiSegment { start, end, text: text.to_string() }
    }

    fn segs(n: usize, text: &str) -> Vec<AiSegment> {
        (0..n).map(|i| seg(i as f64 * 10.0, i as f64 * 10.0 + 10.0, text)).collect()
    }

    fn spec(backend: &str, url: &str) -> LlmSpec {
        LlmSpec { backend: backend.into(), model: Some("m".into()), url: Some(url.into()), api_key: None }
    }

    #[test]
    fn short_transcripts_are_one_window() {
        assert_eq!(chunk_segments(&segs(5, "hello"), 100, 10), vec![(0, 5)]);
    }

    #[test]
    fn windows_overlap_and_cover_everything() {
        // Every line is the same length (single-digit index, three-digit times): 22 tokens each,
        // so a 110-token budget holds five of the nine.
        let segments: Vec<AiSegment> =
            (0..9).map(|i| seg(100.0 + i as f64 * 10.0, 110.0 + i as f64 * 10.0, &"x".repeat(63))).collect();
        assert_eq!(estimate_tokens(&segment_line(&segments, 0)), 22);
        let windows = chunk_segments(&segments, 110, 2);
        assert_eq!(windows, vec![(0, 5), (3, 8), (6, 9)]);
    }

    #[test]
    fn windows_always_advance() {
        let segments = segs(4, &"x".repeat(5000));
        assert_eq!(chunk_segments(&segments, 1000, 10), vec![(0, 1), (1, 2), (2, 3), (3, 4)]);
    }

    #[test]
    fn json_is_found_in_prose_and_after_thinking() {
        let ads = json!({ "ads": [{ "start_index": 1, "end_index": 2 }] });
        assert_eq!(extract_json(r#" {"ads":[{"start_index":1,"end_index":2}]} "#), Some(ads.clone()));
        assert_eq!(
            extract_json("Sure! Here you go:\n```json\n{\"ads\": [{\"start_index\": 1, \"end_index\": 2}]}\n```"),
            Some(ads.clone())
        );
        assert_eq!(
            extract_json("<think>maybe {not json}</think>\n{\"ads\":[{\"start_index\":1,\"end_index\":2}]}"),
            Some(ads)
        );
        assert_eq!(extract_json("[1, 2]"), Some(json!([1, 2])));
        assert_eq!(extract_json("no ads here"), None);
        assert_eq!(extract_json("{broken"), None);
    }

    #[test]
    fn spans_are_clamped_to_the_window() {
        let segments = segs(20, "t");
        let reply = json!({ "ads": [
            { "start_index": 3, "end_index": 4 },
            { "start_index": "9", "end_index": 7 },
            { "start_index": 0, "end_index": 99 },
            { "start_index": 15, "end_index": 18 },
            { "start_index": 6 },
            "junk",
        ]});
        let spans = window_spans(&segments, 2, 12, Some(&reply));
        assert_eq!(spans, vec![(30.0, 50.0), (70.0, 100.0), (20.0, 120.0)]);
        let bare = json!([{ "start_index": 2.7, "end_index": 2 }]);
        assert_eq!(window_spans(&segments, 0, 20, Some(&bare)), vec![(20.0, 30.0)]);
        assert!(window_spans(&segments, 0, 20, Some(&json!({ "ads": [] }))).is_empty());
        assert!(window_spans(&segments, 0, 20, None).is_empty());
    }

    #[test]
    fn spans_merge_when_overlapping_or_close() {
        let spans = vec![(100.0, 120.0), (0.0, 30.0), (33.0, 40.0), (110.0, 115.0), (50.0, 60.12345)];
        let merged = merge_spans(spans, 5.0);
        let pairs: Vec<(f64, f64)> = merged.iter().map(|s| (s.start, s.end)).collect();
        assert_eq!(pairs, vec![(0.0, 40.0), (50.0, 60.123), (100.0, 120.0)]);
        assert!(merge_spans(Vec::new(), 5.0).is_empty());
    }

    #[test]
    fn chat_endpoints_follow_the_sidecar() {
        let url = |backend: &str, base: &str| chat_request(&spec(backend, base), "s", "u", 1024).unwrap().0;
        assert_eq!(url("remote", "http://h:1/v1/"), "http://h:1/v1/chat/completions");
        assert_eq!(url("remote", "http://h:1/v1/chat/completions"), "http://h:1/v1/chat/completions");
        assert_eq!(url("anthropic", "https://api.z.ai/api/anthropic"), "https://api.z.ai/api/anthropic/v1/messages");
        assert_eq!(url("anthropic", "https://h/v1"), "https://h/v1/messages");
        assert_eq!(url("anthropic", "https://h/v1/messages"), "https://h/v1/messages");
        assert!(chat_request(&spec("remote", " "), "s", "u", 1024).is_err());
        assert!(chat_request(&spec("local", "http://h"), "s", "u", 1024).is_err());

        let (_, body) = chat_request(&spec("anthropic", "https://h"), "sys", "usr", 1024).unwrap();
        assert_eq!(body["system"], "sys");
        assert_eq!(body["messages"], json!([{ "role": "user", "content": "usr" }]));
        let (_, body) = chat_request(&spec("remote", "https://h"), "sys", "usr", 1024).unwrap();
        assert_eq!(body["messages"][0], json!({ "role": "system", "content": "sys" }));
        assert_eq!(body["temperature"], 0.1);
    }

    #[test]
    fn openai_gets_max_completion_tokens_and_others_keep_max_tokens() {
        for base in ["https://api.openai.com/v1", "https://API.OPENAI.COM:443/v1/", "https://api.openai.com/v1/chat/completions"] {
            let (url, body) = chat_request(&spec("remote", base), "s", "u", 1024).unwrap();
            assert!(is_openai_chat(&url), "{url}");
            assert_eq!(body["max_completion_tokens"], max_tokens(), "{base}");
            assert!(body.get("max_tokens").is_none(), "{base}");
            assert_eq!(body["temperature"], 0.1);
        }
        for base in ["http://ollama:11434/v1", "http://api.openai.com/v1", "https://api.openai.com:8443/v1", "https://api.openai.com.evil/v1"] {
            let (url, body) = chat_request(&spec("remote", base), "s", "u", 1024).unwrap();
            assert!(!is_openai_chat(&url), "{url}");
            assert_eq!(body["max_tokens"], max_tokens(), "{base}");
            assert!(body.get("max_completion_tokens").is_none(), "{base}");
        }
        let (_, body) = chat_request(&spec("anthropic", "https://api.anthropic.com"), "s", "u", 1024).unwrap();
        assert_eq!(body["max_tokens"], max_tokens());
    }

    #[test]
    fn only_openais_temperature_error_is_a_temperature_rejection() {
        let err = |param: &str, code: &str| json!({ "error": { "param": param, "code": code } }).to_string();
        assert!(rejected_temperature(400, &err("temperature", "unsupported_value")));
        assert!(rejected_temperature(400, &err("temperature", "unsupported_parameter")));
        assert!(!rejected_temperature(400, &err("reasoning_effort", "unsupported_parameter")));
        assert!(!rejected_temperature(400, &err("temperature", "invalid_type")));
        assert!(!rejected_temperature(401, &err("temperature", "unsupported_value")));
        assert!(!rejected_temperature(400, "not json"));
    }

    /// A chat endpoint that answers each request with the next reply, recording the bodies it got.
    async fn mock_chat(replies: Vec<(u16, Value)>) -> (String, std::sync::Arc<std::sync::Mutex<Vec<Value>>>) {
        use axum::{extract::State, http::StatusCode, routing::post, Json, Router};
        use std::sync::{Arc, Mutex};
        type Shared = (Arc<Mutex<Vec<Value>>>, Arc<Mutex<std::collections::VecDeque<(u16, Value)>>>);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let state: Shared = (seen.clone(), Arc::new(Mutex::new(replies.into())));
        let app = Router::new()
            .route(
                "/v1/chat/completions",
                post(|State((seen, replies)): State<Shared>, Json(body): Json<Value>| async move {
                    seen.lock().unwrap().push(body);
                    let (status, reply) = replies.lock().unwrap().pop_front().expect("an unexpected request");
                    (StatusCode::from_u16(status).unwrap(), Json(reply))
                }),
            )
            .with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/v1/chat/completions", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (url, seen)
    }

    fn temperature_error(param: &str) -> Value {
        json!({ "error": { "param": param, "code": "unsupported_value", "message": "nope" } })
    }

    fn answer() -> Value {
        json!({ "choices": [{ "message": { "content": "{\"ads\": []}" } }] })
    }

    #[tokio::test]
    async fn openai_is_asked_again_without_a_rejected_temperature() {
        let (url, seen) = mock_chat(vec![(400, temperature_error("temperature")), (200, answer())]).await;
        let llm = spec("remote", &url);
        let (_, payload) = chat_request(&llm, "s", "u", 1024).unwrap();
        let data = send_chat(&reqwest::Client::new(), &llm, &url, payload, true, false).await.unwrap_or_else(|e| panic!("{}", e.into_message()));
        assert_eq!(reply_text("remote", &data).unwrap(), r#"{"ads": []}"#);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0]["temperature"], 0.1);
        assert!(seen[1].get("temperature").is_none(), "{}", seen[1]);
        assert_eq!(seen[1]["messages"], seen[0]["messages"]);
    }

    #[tokio::test]
    async fn other_rejections_are_not_retried() {
        // Another parameter rejected by OpenAI, and a temperature rejection from a server that isn't OpenAI.
        for (param, openai) in [("reasoning_effort", true), ("temperature", false)] {
            let (url, seen) = mock_chat(vec![(400, temperature_error(param))]).await;
            let llm = spec("remote", &url);
            let (_, payload) = chat_request(&llm, "s", "u", 1024).unwrap();
            let err = send_chat(&reqwest::Client::new(), &llm, &url, payload, openai, false).await.unwrap_err().into_message();
            assert!(err.contains("400"), "{err}");
            assert_eq!(seen.lock().unwrap().len(), 1, "{param} {openai}");
        }
    }

    #[test]
    fn reply_text_reads_both_formats() {
        let openai = json!({ "choices": [{ "message": { "content": "hi" } }] });
        assert_eq!(reply_text("remote", &openai).unwrap(), "hi");
        assert!(reply_text("remote", &json!({})).is_err());
        let anthropic = json!({ "content": [
            { "type": "thinking", "thinking": "hm" }, { "type": "text", "text": "a" }, { "type": "text", "text": "b" },
        ]});
        assert_eq!(reply_text("anthropic", &anthropic).unwrap(), "ab");
    }

    #[test]
    fn retry_waits_honour_retry_after() {
        assert_eq!(retry_wait(Some("1.5"), 0), Duration::from_millis(1500));
        assert_eq!(retry_wait(Some("soon"), 2), Duration::from_secs(4));
        assert_eq!(retry_wait(None, 0), Duration::from_secs(1));
        assert_eq!(retry_wait(Some("600"), 0), Duration::from_secs(30));
    }

    #[test]
    fn prompt_numbers_segments() {
        let segments = vec![seg(0.4, 12.6, "intro"), seg(12.6, 30.0, "sponsor")];
        let prompt = window_prompt(&segments, 1, 2, AD_INSTRUCTION);
        assert!(prompt.ends_with("\n\n1: [13-30] sponsor"), "{prompt}");
        assert!(prompt.contains(r#"{"ads": [{"start_index": N, "end_index": M}]}"#), "{prompt}");
    }

    #[test]
    fn prompts_take_custom_text_and_podcast_rules() {
        let defaults = AdPrompts::default();
        assert_eq!(defaults.system, AD_SYSTEM_PROMPT);
        assert_eq!(defaults.instruction, AD_INSTRUCTION);
        let custom = AdPrompts::new(Some(" only sponsors "), Some(" just json "), None);
        assert_eq!(custom.system, "only sponsors");
        assert_eq!(custom.instruction, "just json");
        // Blank text means "use the default".
        assert_eq!(AdPrompts::new(Some("  "), Some(""), Some("")), defaults);
        let with_podcast = AdPrompts::new(None, None, Some("Patreon plugs count as ads."));
        assert!(with_podcast.system.starts_with(AD_SYSTEM_PROMPT));
        assert!(with_podcast.system.ends_with("Additional rules for this podcast:\nPatreon plugs count as ads."));
        assert_eq!(with_podcast.instruction, AD_INSTRUCTION);
    }
}
