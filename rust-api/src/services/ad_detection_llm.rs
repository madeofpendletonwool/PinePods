//! Ad detection against a remote LLM, run by the API itself so it works without the sidecar: an
//! OpenAI-compatible `/chat/completions` endpoint (`remote`) or an Anthropic Messages endpoint
//! (`anthropic`). A port of the sidecar's `/detect_ads` (pinepods-ai/main.py): same prompt, windows,
//! span merging and retries. The `local` (bundled GGUF) backend still goes through the sidecar.

use std::time::Duration;

use serde_json::{json, Value};
use tracing::{info, warn};

use crate::services::ai_client::{AdDetectResult, AdSpan, AiSegment, LlmSpec};

const AD_SYSTEM_PROMPT: &str = "You are an expert at detecting advertisements and sponsor reads in podcast \
transcripts. Ads include host-read sponsor spots, promo codes, 'this episode is \
brought to you by', dynamically inserted ads, promos for other podcasts or shows, \
and calls to visit a sponsor's site. Episodes often open with one or more ads before \
the show itself starts, so the first segments can be ads with no lead-in. Normal show \
content, listener mail, and self-promotion of the show's own membership are NOT ads \
unless they are a paid sponsor read. Be precise about boundaries.";

/// Remote endpoints have large context windows, so windows are big: fewer requests, gentler on
/// provider rate limits.
const WINDOW_CHARS: usize = 16000;
const WINDOW_OVERLAP: usize = 10;
/// Ad spans closer than this (seconds) are merged.
const MERGE_GAP: f64 = 5.0;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(300);
const ERROR_BODY_LIMIT: usize = 200;

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}

/// `AI_LLM_MAX_TOKENS`, as for the sidecar.
fn max_tokens() -> usize {
    env_usize("AI_LLM_MAX_TOKENS", 1024)
}

/// `AI_LLM_MAX_RETRIES`, as for the sidecar: attempts on 429/5xx before giving up.
fn max_retries() -> usize {
    env_usize("AI_LLM_MAX_RETRIES", 4).max(1)
}

/// Detect ad spans in a transcript with a `remote` or `anthropic` LLM. `on_progress` gets a
/// 0.0–1.0 fraction after each window.
pub async fn detect_ads(
    segments: &[AiSegment],
    llm: &LlmSpec,
    mut on_progress: impl FnMut(f64),
) -> Result<AdDetectResult, String> {
    if segments.is_empty() {
        return Ok(AdDetectResult { segments: Vec::new() });
    }
    let started = std::time::Instant::now();
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(REQUEST_TIMEOUT)
        .build()
        .map_err(|e| e.to_string())?;
    let windows = chunk_segments(segments, WINDOW_CHARS, WINDOW_OVERLAP);
    let mut spans = Vec::new();
    for (i, &(lo, hi)) in windows.iter().enumerate() {
        let raw = llm_chat(&client, llm, AD_SYSTEM_PROMPT, &window_prompt(segments, lo, hi)).await?;
        spans.extend(window_spans(segments, lo, hi, extract_json(&raw).as_ref()));
        on_progress((i + 1) as f64 / windows.len() as f64);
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

/// Split segments into `[lo, hi)` windows bounded by a character budget, overlapping by `overlap`
/// segments so an ad straddling a window boundary is still seen whole.
fn chunk_segments(segments: &[AiSegment], max_chars: usize, overlap: usize) -> Vec<(usize, usize)> {
    let mut windows = Vec::new();
    let n = segments.len();
    let mut i = 0;
    while i < n {
        let (mut chars, mut j) = (0, i);
        while j < n && chars < max_chars {
            chars += segments[j].text.chars().count() + 12; // the index/timestamp prefix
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

fn window_prompt(segments: &[AiSegment], lo: usize, hi: usize) -> String {
    let lines: Vec<String> = (lo..hi)
        .map(|i| {
            let s = &segments[i];
            format!("{}: [{:.0}-{:.0}] {}", i, s.start, s.end, s.text)
        })
        .collect();
    format!(
        "Below are numbered podcast transcript segments as `index: [start-end] text`.\n\
         Identify contiguous runs of segments that are advertisements or sponsor reads.\n\
         Respond with ONLY JSON: {{\"ads\": [{{\"start_index\": N, \"end_index\": M}}]}} where each \
         object is one contiguous ad spanning segment indices N..M inclusive. If there are \
         no ads, respond {{\"ads\": []}}.\n\n{}",
        lines.join("\n")
    )
}

/// Best-effort parse of an LLM reply into JSON, tolerating prose around it and a leading
/// `<think>…</think>` block from reasoning models.
fn extract_json(text: &str) -> Option<Value> {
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
fn as_index(v: &Value) -> Option<i64> {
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
fn chat_request(llm: &LlmSpec, system: &str, user: &str) -> Result<(String, Value), String> {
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
            let payload = json!({
                "model": model,
                "messages": [{ "role": "system", "content": system }, { "role": "user", "content": user }],
                "temperature": 0.1,
                "max_tokens": max_tokens(),
            });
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
                "max_tokens": max_tokens(),
                "temperature": 0.1,
                "system": system,
                "messages": [{ "role": "user", "content": user }],
            });
            Ok((url, payload))
        }
        other => Err(format!("LLM backend '{}' is not a remote backend", other)),
    }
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

async fn llm_chat(client: &reqwest::Client, llm: &LlmSpec, system: &str, user: &str) -> Result<String, String> {
    let (url, payload) = chat_request(llm, system, user)?;
    let mut req = client.post(&url).json(&payload);
    if let Some(key) = llm.api_key.as_deref().filter(|k| !k.is_empty()) {
        req = req.bearer_auth(key);
        if llm.backend == "anthropic" {
            req = req.header("x-api-key", key); // z.ai accepts either
        }
    }
    if llm.backend == "anthropic" {
        req = req.header("anthropic-version", "2023-06-01");
    }
    let data = post_with_retry(req, &url).await?;
    reply_text(&llm.backend, &data)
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
async fn post_with_retry(req: reqwest::RequestBuilder, url: &str) -> Result<Value, String> {
    let attempts = max_retries();
    let mut last_status = String::new();
    for attempt in 0..attempts {
        let req = req.try_clone().ok_or_else(|| "LLM request can't be retried".to_string())?;
        let resp = req.send().await.map_err(|e| format!("LLM endpoint unreachable at {} ({})", url, e))?;
        let status = resp.status();
        let retry_after = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).map(str::to_string);
        let body = resp.text().await.map_err(|e| format!("reading the LLM response from {}: {}", url, e))?;
        if status.as_u16() == 429 || status.is_server_error() {
            last_status = format!("{}: {}", status, truncate(body.trim()));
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
            return Err(format!("{} returned {}: {}", url, status, truncate(body.trim())));
        }
        return serde_json::from_str(&body)
            .map_err(|e| format!("LLM response from {} is not JSON ({}): {}", url, e, truncate(body.trim())));
    }
    Err(format!(
        "LLM endpoint rate-limited/unavailable after {} attempts ({}). Check your provider's \
         balance/plan/rate limits or try a lighter model.",
        attempts, last_status
    ))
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
        assert_eq!(chunk_segments(&segs(5, "hello"), 16000, 10), vec![(0, 5)]);
    }

    #[test]
    fn windows_overlap_and_cover_everything() {
        // 88 chars + 12 per segment: 10 segments fill a 1000-char window.
        let segments = segs(30, &"x".repeat(88));
        let windows = chunk_segments(&segments, 1000, 3);
        assert_eq!(windows, vec![(0, 10), (7, 17), (14, 24), (21, 30)]);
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
        let url = |backend: &str, base: &str| chat_request(&spec(backend, base), "s", "u").unwrap().0;
        assert_eq!(url("remote", "http://h:1/v1/"), "http://h:1/v1/chat/completions");
        assert_eq!(url("remote", "http://h:1/v1/chat/completions"), "http://h:1/v1/chat/completions");
        assert_eq!(url("anthropic", "https://api.z.ai/api/anthropic"), "https://api.z.ai/api/anthropic/v1/messages");
        assert_eq!(url("anthropic", "https://h/v1"), "https://h/v1/messages");
        assert_eq!(url("anthropic", "https://h/v1/messages"), "https://h/v1/messages");
        assert!(chat_request(&spec("remote", " "), "s", "u").is_err());
        assert!(chat_request(&spec("local", "http://h"), "s", "u").is_err());

        let (_, body) = chat_request(&spec("anthropic", "https://h"), "sys", "usr").unwrap();
        assert_eq!(body["system"], "sys");
        assert_eq!(body["messages"], json!([{ "role": "user", "content": "usr" }]));
        let (_, body) = chat_request(&spec("remote", "https://h"), "sys", "usr").unwrap();
        assert_eq!(body["messages"][0], json!({ "role": "system", "content": "sys" }));
        assert_eq!(body["temperature"], 0.1);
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
        let prompt = window_prompt(&segments, 1, 2);
        assert!(prompt.ends_with("\n\n1: [13-30] sponsor"), "{prompt}");
        assert!(prompt.contains(r#"{"ads": [{"start_index": N, "end_index": M}]}"#), "{prompt}");
    }
}
