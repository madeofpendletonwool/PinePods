//! Transcription through any OpenAI-compatible `POST {base}/audio/transcriptions` endpoint (OpenAI,
//! Groq, whisper.cpp, faster-whisper-server/speaches, ...), so it works without the sidecar.
//!
//! The episode is decoded to 16 kHz mono PCM, cut into chunks at quiet points and posted one WAV
//! at a time. Requests carry only `file`, `model`, `response_format` and `language`: some servers
//! reject fields they don't know. Servers that return no segments get one segment per chunk.

mod audio;

use std::time::Duration;

use reqwest::multipart::{Form, Part};
use serde::Deserialize;

use crate::services::ai_client::{AiSegment, TranscribeResult};
use crate::services::ai_settings::RemoteAsr;
use audio::SAMPLE_RATE;

/// Per request; a slow CPU server can take minutes for a 13-minute chunk.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// Characters of an error response body quoted in the error message.
const ERROR_BODY_LIMIT: usize = 300;

/// Transcribe a local audio file. `on_progress` is called with a 0.0–1.0 fraction per chunk.
pub async fn transcribe(
    file_path: &str,
    asr: &RemoteAsr,
    mut on_progress: impl FnMut(f64),
) -> Result<TranscribeResult, String> {
    let pcm = audio::decode_pcm(file_path).await?;
    let bounds = audio::chunk_bounds(&pcm, asr.chunk_seconds as usize * SAMPLE_RATE);
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(REQUEST_TIMEOUT)
        .build()
        .map_err(|e| e.to_string())?;

    let seconds = |sample: usize| sample as f64 / SAMPLE_RATE as f64;
    let mut segments = Vec::new();
    let mut language = None;
    for (i, &(start, end)) in bounds.iter().enumerate() {
        let body = post_chunk(&client, asr, audio::wav(&pcm[start..end]))
            .await
            .map_err(|e| format!("Transcribing part {}/{}: {}", i + 1, bounds.len(), e))?;
        let chunk = parse_response(&body);
        language = language.or(chunk.language.clone());
        segments.extend(place_segments(chunk, seconds(start), seconds(end)));
        on_progress((i + 1) as f64 / bounds.len() as f64);
    }

    let text = segments.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join(" ");
    Ok(TranscribeResult {
        language: language.or_else(|| asr.language.clone()).unwrap_or_default(),
        text,
        segments,
        model: asr.model.clone(),
        duration: seconds(pcm.len()),
    })
}

async fn post_chunk(client: &reqwest::Client, asr: &RemoteAsr, wav: Vec<u8>) -> Result<String, String> {
    let file = Part::bytes(wav).file_name("chunk.wav").mime_str("audio/wav").map_err(|e| e.to_string())?;
    let mut form = Form::new()
        .part("file", file)
        .text("model", asr.model.clone())
        .text("response_format", "verbose_json");
    if let Some(language) = &asr.language {
        form = form.text("language", language.clone());
    }
    let url = format!("{}/audio/transcriptions", asr.url);
    let mut req = client.post(&url).multipart(form);
    if let Some(key) = &asr.api_key {
        req = req.bearer_auth(key);
    }
    let resp = req.send().await.map_err(|e| format!("transcription server unreachable at {} ({})", url, e))?;
    let status = resp.status();
    let body = resp.text().await.map_err(|e| format!("reading the response from {}: {}", url, e))?;
    if !status.is_success() {
        return Err(format!("{} returned {}: {}", url, status, truncate(body.trim(), ERROR_BODY_LIMIT)));
    }
    Ok(body)
}

fn truncate(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((i, _)) => format!("{}…", &text[..i]),
        None => text.to_string(),
    }
}

#[derive(Debug, Deserialize)]
struct VerboseJson {
    #[serde(default)]
    text: String,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    segments: Option<Vec<RawSegment>>,
}

#[derive(Debug, Deserialize)]
struct RawSegment {
    #[serde(default)]
    start: f64,
    #[serde(default)]
    end: f64,
    #[serde(default)]
    text: String,
}

/// One chunk's transcript, with times relative to the chunk.
#[derive(Debug, Default, PartialEq)]
struct ChunkTranscript {
    text: String,
    language: Option<String>,
    segments: Vec<(f64, f64, String)>,
}

/// Read a `verbose_json` (or plain `json`) response; a body that isn't JSON is the text itself.
fn parse_response(body: &str) -> ChunkTranscript {
    match serde_json::from_str::<VerboseJson>(body) {
        Ok(v) => ChunkTranscript {
            text: v.text.trim().to_string(),
            language: v.language.map(|l| l.trim().to_string()).filter(|l| !l.is_empty()),
            segments: v.segments.unwrap_or_default().into_iter().map(|s| (s.start, s.end, s.text)).collect(),
        },
        Err(_) => ChunkTranscript { text: body.trim().to_string(), ..Default::default() },
    }
}

/// Segments in episode time: the server's, shifted by the chunk start, or the whole chunk as one
/// segment when it returned none. Empty texts are dropped.
fn place_segments(chunk: ChunkTranscript, start: f64, end: f64) -> Vec<AiSegment> {
    let segment = |s: f64, e: f64, text: &str| {
        let text = text.trim();
        (!text.is_empty()).then(|| AiSegment { start: s, end: e, text: text.to_string(), speaker: None })
    };
    if chunk.segments.is_empty() {
        return segment(start, end, &chunk.text).into_iter().collect();
    }
    chunk
        .segments
        .iter()
        .filter_map(|(s, e, text)| segment(start + s, (start + e).min(end), text))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn times(segments: &[AiSegment]) -> Vec<(f64, f64, &str)> {
        segments.iter().map(|s| (s.start, s.end, s.text.as_str())).collect()
    }

    #[test]
    fn verbose_json_with_segments() {
        let chunk = parse_response(
            r#"{"text":" hello there ","language":"english","duration":4.0,"segments":[
                {"id":0,"start":0.0,"end":1.5,"text":" hello"},{"start":1.5,"end":4.0,"text":"there"}]}"#,
        );
        assert_eq!(chunk.text, "hello there");
        assert_eq!(chunk.language.as_deref(), Some("english"));
        assert_eq!(chunk.segments.len(), 2);
    }

    #[test]
    fn json_without_segments() {
        let bodies = [
            r#"{"text":"only text"}"#,
            r#"{"text":"only text","segments":[]}"#,
            r#"{"text":"only text","segments":null}"#,
        ];
        for body in bodies {
            let chunk = parse_response(body);
            assert_eq!(chunk.text, "only text", "{body}");
            assert!(chunk.segments.is_empty(), "{body}");
            assert_eq!(chunk.language, None);
        }
    }

    #[test]
    fn a_body_that_is_not_json_is_the_text() {
        let chunk = parse_response("  just words\n");
        assert_eq!(chunk, ChunkTranscript { text: "just words".into(), ..Default::default() });
    }

    #[test]
    fn segments_are_shifted_by_the_chunk_start() {
        let chunk = parse_response(
            r#"{"text":"a b","segments":[{"start":0.5,"end":2.0,"text":"a"},{"start":2.0,"end":9.9,"text":"b"}]}"#,
        );
        let placed = place_segments(chunk, 600.0, 609.0);
        assert_eq!(times(&placed), vec![(600.5, 602.0, "a"), (602.0, 609.0, "b")]);
    }

    #[test]
    fn a_chunk_without_segments_becomes_one_segment() {
        let placed = place_segments(parse_response(r#"{"text":" whole chunk ","segments":[]}"#), 30.0, 60.0);
        assert_eq!(times(&placed), vec![(30.0, 60.0, "whole chunk")]);
    }

    #[test]
    fn empty_texts_are_skipped() {
        assert!(place_segments(parse_response(r#"{"text":"  "}"#), 0.0, 10.0).is_empty());
        let chunk = parse_response(
            r#"{"text":"x","segments":[{"start":0,"end":1,"text":" "},{"start":1,"end":2,"text":"x"}]}"#,
        );
        assert_eq!(times(&place_segments(chunk, 0.0, 10.0)), vec![(1.0, 2.0, "x")]);
    }

    #[test]
    fn long_error_bodies_are_truncated() {
        assert_eq!(truncate("abcdef", 3), "abc…");
        assert_eq!(truncate("abc", 3), "abc");
    }
}
