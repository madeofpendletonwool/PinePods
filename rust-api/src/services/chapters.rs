//! Show chapters extraction (embedded ID3/MP4 tags via `ffprobe`) and automatic LLM generation
//! from completed transcripts, persisted in `EpisodeChapters` and served alongside Podcasting 2.0
//! feed chapters.

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::Row;
use tokio::process::Command;
use tracing::{debug, info, warn};

use crate::database::dialect::dialect_match;
use crate::database::DatabasePool;
use crate::services::ai_client::AiSegment;
use crate::services::{ad_detection_llm, ai_settings};

pub const SOURCE_EMBEDDED: &str = "embedded";
pub const SOURCE_AI: &str = "ai";

/// Budget for the condensed transcript sent to the LLM for chapter generation.
const MAX_PROMPT_TRANSCRIPT_CHARS: usize = 18_000;
/// Minimum spacing (seconds) between consecutive AI-generated chapters.
const MIN_CHAPTER_GAP_SECONDS: i32 = 20;
/// Minimum episode duration (seconds) before auto-generating AI chapters.
const MIN_AI_CHAPTER_DURATION_SECONDS: f64 = 120.0;

const CHAPTERS_SYSTEM_PROMPT: &str = "\
You generate clean, podcast-style chapter markers from a timestamped episode transcript.

Rules:
- Respond ONLY with JSON of the form {\"chapters\": [{\"startTime\": 0, \"title\": \"...\"}, ...]}.
- `startTime` must be an integer number of seconds from the start of the episode.
- Produce between 4 and 12 chronological chapters (fewer for short episodes) marking real topic \
transitions.
- Start the first chapter at 0 (Introduction / opening topic).
- Keep chapter titles concise, specific, and informative (3 to 8 words, no leading numbers or \
timestamps).
- Do not make separate chapters for sponsor reads or advertisements.";

/// One chapter matching the Podcasting 2.0 JSON Chapters schema (`startTime`, `title`, `url`, `img`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, utoipa::ToSchema)]
#[allow(non_snake_case)]
pub struct EpisodeChapter {
    pub startTime: i32,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub img: Option<String>,
}

fn in_flight() -> &'static Mutex<HashSet<i32>> {
    static S: OnceLock<Mutex<HashSet<i32>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashSet::new()))
}

struct InFlightGuard(i32);
impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if let Ok(mut set) = in_flight().lock() {
            set.remove(&self.0);
        }
    }
}

/// Read persisted chapters for an episode, preferring `embedded` over `ai`.
pub async fn get_stored_chapters(
    db_pool: &DatabasePool,
    episode_id: i32,
) -> Result<Option<(String, Vec<EpisodeChapter>)>, String> {
    let row: Option<(String, String)> = dialect_match!(db_pool, {
        pg(pool) => q::query(r#"
            SELECT source, chapters
            FROM "EpisodeChapters"
            WHERE episodeid = $1
            ORDER BY CASE WHEN source = 'embedded' THEN 0 ELSE 1 END, createdat DESC
            LIMIT 1
        "#)
        .bind(episode_id)
        .fetch_optional(pool)
        .await
        .map_err(|e| e.to_string())?
        .and_then(|r| Some((r.try_get("source").ok()?, r.try_get("chapters").ok()?))),
        mysql(pool) => sqlx::query(r#"
            SELECT Source, Chapters
            FROM EpisodeChapters
            WHERE EpisodeID = ?
            ORDER BY CASE WHEN Source = 'embedded' THEN 0 ELSE 1 END, CreatedAt DESC
            LIMIT 1
        "#)
        .bind(episode_id)
        .fetch_optional(pool)
        .await
        .map_err(|e| e.to_string())?
        .and_then(|r| Some((r.try_get("Source").ok()?, r.try_get("Chapters").ok()?))),
    });
    let Some((source, json)) = row else {
        return Ok(None);
    };
    let chapters: Vec<EpisodeChapter> = serde_json::from_str(&json).map_err(|e| e.to_string())?;
    if chapters.is_empty() {
        return Ok(None);
    }
    Ok(Some((source, chapters)))
}

/// Replace stored chapters for `episode_id` with `source` (`embedded` or `ai`).
pub async fn save_chapters(
    db_pool: &DatabasePool,
    episode_id: i32,
    source: &str,
    chapters: &[EpisodeChapter],
) -> Result<(), String> {
    if chapters.is_empty() {
        return Ok(());
    }
    let json = serde_json::to_string(chapters).map_err(|e| e.to_string())?;
    dialect_match!(db_pool, {
        pg(pool) => {
            q::query(r#"DELETE FROM "EpisodeChapters" WHERE episodeid = $1 AND source = $2"#)
                .bind(episode_id)
                .bind(source)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
            q::query(r#"
                INSERT INTO "EpisodeChapters" (episodeid, source, chapters)
                VALUES ($1, $2, $3)
            "#)
            .bind(episode_id)
            .bind(source)
            .bind(&json)
            .execute(pool)
            .await
            .map_err(|e| e.to_string())?;
        },
        mysql(pool) => {
            sqlx::query("DELETE FROM EpisodeChapters WHERE EpisodeID = ? AND Source = ?")
                .bind(episode_id)
                .bind(source)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
            sqlx::query(
                "INSERT INTO EpisodeChapters (EpisodeID, Source, Chapters) VALUES (?, ?, ?)",
            )
            .bind(episode_id)
            .bind(source)
            .bind(&json)
            .execute(pool)
            .await
            .map_err(|e| e.to_string())?;
        },
    });
    Ok(())
}

/// Whether the episode already has a Podcasting 2.0 `chaptersurl` in the feed.
async fn has_feed_chapters_url(db_pool: &DatabasePool, episode_id: i32) -> bool {
    let url: Option<String> = dialect_match!(db_pool, {
        pg(pool) => q::query(r#"SELECT chaptersurl FROM "Episodes" WHERE episodeid = $1"#)
            .bind(episode_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten()
            .and_then(|r| r.try_get("chaptersurl").ok().flatten()),
        mysql(pool) => sqlx::query("SELECT ChaptersUrl FROM Episodes WHERE EpisodeID = ?")
            .bind(episode_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten()
            .and_then(|r| r.try_get("ChaptersUrl").ok().flatten()),
    });
    url.is_some_and(|u| !u.trim().is_empty())
}

/// Extract embedded ID3 / MP4 / Matroska / Opus chapters from a local media file using `ffprobe`.
pub async fn extract_embedded_chapters(file_path: &str) -> Result<Vec<EpisodeChapter>, String> {
    let output = Command::new("ffprobe")
        .args(["-v", "quiet", "-print_format", "json", "-show_chapters", file_path])
        .output()
        .await
        .map_err(|e| format!("failed to run ffprobe: {}", e))?;

    if !output.status.success() {
        return Ok(Vec::new());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(parse_ffprobe_chapters(&stdout))
}

pub fn parse_ffprobe_chapters(stdout: &str) -> Vec<EpisodeChapter> {
    let Ok(val) = serde_json::from_str::<Value>(stdout) else {
        return Vec::new();
    };
    let Some(arr) = val.get("chapters").and_then(Value::as_array) else {
        return Vec::new();
    };

    let mut chapters: Vec<EpisodeChapter> = arr
        .iter()
        .enumerate()
        .filter_map(|(i, item)| {
            let start = item
                .get("start_time")
                .and_then(parse_time_value)
                .or_else(|| {
                    let s = item.get("start").and_then(Value::as_i64)?;
                    Some((s / 1000).max(0) as i32)
                })?;
            let tags = item.get("tags");
            let title = tags
                .and_then(|t| t.get("title").or_else(|| t.get("TITLE")))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("Chapter {}", i + 1));
            let url = tags
                .and_then(|t| t.get("url").or_else(|| t.get("URL")))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
                .map(str::to_string);
            Some(EpisodeChapter { startTime: start.max(0), title, url, img: None })
        })
        .collect();

    chapters.sort_by_key(|c| c.startTime);
    chapters
}

/// Extract embedded chapters from `file_path` and persist them if found.
/// Returns `true` if embedded chapters were found and stored.
pub async fn extract_and_store_embedded(
    db_pool: &DatabasePool,
    episode_id: i32,
    file_path: &str,
) -> bool {
    match extract_embedded_chapters(file_path).await {
        Ok(chapters) if !chapters.is_empty() => {
            if let Err(e) = save_chapters(db_pool, episode_id, SOURCE_EMBEDDED, &chapters).await {
                warn!("Failed to store embedded chapters for episode {}: {}", episode_id, e);
                return false;
            }
            info!("Extracted {} embedded chapters for episode {}", chapters.len(), episode_id);
            true
        }
        Ok(_) => false,
        Err(e) => {
            debug!("ffprobe chapter extraction skipped for episode {}: {}", episode_id, e);
            false
        }
    }
}

/// Spawn background AI chapter generation after transcription finishes if the episode has no feed
/// chapters URL and no embedded chapters yet.
pub fn maybe_generate_chapters_after_transcript(
    db_pool: DatabasePool,
    episode_id: i32,
    segments: Vec<AiSegment>,
    duration: f64,
    force: bool,
) {
    tokio::spawn(async move {
        if let Err(e) = generate_chapters_if_missing(&db_pool, episode_id, &segments, duration, force).await {
            warn!("Auto chapter generation failed for episode {}: {}", episode_id, e);
        }
    });
}

/// Generate AI chapters for `episode_id` from `segments` when neither feed nor embedded chapters exist.
pub async fn generate_chapters_if_missing(
    db_pool: &DatabasePool,
    episode_id: i32,
    segments: &[AiSegment],
    duration: f64,
    force: bool,
) -> Result<Vec<EpisodeChapter>, String> {
    if segments.is_empty() {
        return Ok(Vec::new());
    }
    let total_dur = if duration > 0.0 {
        duration
    } else {
        segments.last().map(|s| s.end).unwrap_or(0.0)
    };
    if total_dur < MIN_AI_CHAPTER_DURATION_SECONDS {
        debug!("Skipping AI chapters for episode {} (duration {:.0}s too short)", episode_id, total_dur);
        return Ok(Vec::new());
    }

    if !force {
        if has_feed_chapters_url(db_pool, episode_id).await {
            debug!("Episode {} has feed chapters URL; skipping AI chapters", episode_id);
            return Ok(Vec::new());
        }
        if let Ok(Some((src, existing))) = get_stored_chapters(db_pool, episode_id).await {
            debug!("Episode {} already has {} {} chapters; skipping AI chapters", episode_id, existing.len(), src);
            return Ok(existing);
        }
    }

    if ai_settings::ad_route(db_pool).await != ai_settings::AiRoute::Remote {
        debug!("No remote LLM configured; skipping AI chapters for episode {}", episode_id);
        return Ok(Vec::new());
    }
    let llm = ai_settings::resolve_llm_spec(db_pool).await?;

    {
        let mut set = in_flight().lock().map_err(|_| "chapter in-flight lock poisoned".to_string())?;
        if !set.insert(episode_id) {
            debug!("Chapter generation already in progress for episode {}", episode_id);
            return Ok(Vec::new());
        }
    }
    let _guard = InFlightGuard(episode_id);

    let (podcast_name, episode_title, episode_desc) = load_episode_header(db_pool, episode_id).await;
    let prompt = build_chapters_prompt(&podcast_name, &episode_title, &episode_desc, total_dur, segments);
    let reply = ad_detection_llm::chat(&llm, CHAPTERS_SYSTEM_PROMPT, &prompt).await?;
    let chapters = parse_and_clean_chapters(&reply, total_dur);
    if chapters.len() < 2 {
        debug!("LLM returned fewer than 2 usable chapters for episode {}; not storing", episode_id);
        return Ok(Vec::new());
    }

    save_chapters(db_pool, episode_id, SOURCE_AI, &chapters).await?;
    info!("Generated {} AI chapters for episode {}", chapters.len(), episode_id);
    Ok(chapters)
}

async fn load_episode_header(db_pool: &DatabasePool, episode_id: i32) -> (String, String, String) {
    dialect_match!(db_pool, {
        pg(pool) => q::query(r#"
            SELECT p.podcastname, e.episodetitle, e.episodedescription
            FROM "Episodes" e
            LEFT JOIN "Podcasts" p ON p.podcastid = e.podcastid
            WHERE e.episodeid = $1 LIMIT 1
        "#)
        .bind(episode_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .map(|r| (
            r.try_get::<Option<String>, _>("podcastname").ok().flatten().unwrap_or_default(),
            r.try_get::<Option<String>, _>("episodetitle").ok().flatten().unwrap_or_default(),
            r.try_get::<Option<String>, _>("episodedescription").ok().flatten().unwrap_or_default(),
        ))
        .unwrap_or_default(),
        mysql(pool) => sqlx::query(r#"
            SELECT p.PodcastName, e.EpisodeTitle, e.EpisodeDescription
            FROM Episodes e
            LEFT JOIN Podcasts p ON p.PodcastID = e.PodcastID
            WHERE e.EpisodeID = ? LIMIT 1
        "#)
        .bind(episode_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .map(|r| (
            r.try_get::<Option<String>, _>("PodcastName").ok().flatten().unwrap_or_default(),
            r.try_get::<Option<String>, _>("EpisodeTitle").ok().flatten().unwrap_or_default(),
            r.try_get::<Option<String>, _>("EpisodeDescription").ok().flatten().unwrap_or_default(),
        ))
        .unwrap_or_default(),
    })
}

fn format_ts(seconds: f64) -> String {
    let total = seconds.max(0.0).floor() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{}:{:02}:{:02}", h, m, s)
    } else {
        format!("{:02}:{:02}", m, s)
    }
}

fn strip_html(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    let mut prev_space = true;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                if !prev_space {
                    out.push(' ');
                    prev_space = true;
                }
            }
            _ if in_tag => {}
            c if c.is_whitespace() => {
                if !prev_space {
                    out.push(' ');
                    prev_space = true;
                }
            }
            c => {
                out.push(c);
                prev_space = false;
            }
        }
        if out.chars().count() >= max_chars {
            break;
        }
    }
    out.trim().to_string()
}

/// Condense transcript segments into chronological timestamped blocks that fit within `max_chars`
/// while evenly covering the entire episode duration.
pub fn condense_transcript_for_chapters(segments: &[AiSegment], duration: f64, max_chars: usize) -> String {
    if segments.is_empty() {
        return String::new();
    }

    // Group segments into roughly ~60 time buckets across the episode (minimum 30s per bucket).
    let bucket_secs = (duration / 60.0).max(30.0);
    let mut buckets: Vec<(f64, String)> = Vec::new();
    let mut cur_bucket_idx: Option<i64> = None;
    let mut cur_start = 0.0;
    let mut cur_text = String::new();

    for seg in segments {
        let idx = (seg.start.max(0.0) / bucket_secs).floor() as i64;
        if cur_bucket_idx != Some(idx) {
            if !cur_text.is_empty() {
                buckets.push((cur_start, std::mem::take(&mut cur_text)));
            }
            cur_bucket_idx = Some(idx);
            cur_start = seg.start.max(0.0);
        }
        let text = seg.text.trim();
        if text.is_empty() {
            continue;
        }
        if !cur_text.is_empty() {
            cur_text.push(' ');
        }
        cur_text.push_str(text);
    }
    if !cur_text.is_empty() {
        buckets.push((cur_start, cur_text));
    }

    let per_bucket = (max_chars / buckets.len().max(1)).clamp(80, 600);
    let mut out = String::with_capacity(max_chars.min(buckets.len() * per_bucket));
    for (start, text) in buckets {
        let snippet: String = text.chars().take(per_bucket).collect();
        let line = format!("[{} | {}s] {}\n", format_ts(start), start.round() as i32, snippet.trim());
        if out.len() + line.len() > max_chars + 200 {
            break;
        }
        out.push_str(&line);
    }
    out
}

fn build_chapters_prompt(
    podcast_name: &str,
    episode_title: &str,
    episode_desc: &str,
    duration: f64,
    segments: &[AiSegment],
) -> String {
    let mut p = String::new();
    if !podcast_name.is_empty() {
        p.push_str(&format!("Podcast: {}\n", podcast_name));
    }
    if !episode_title.is_empty() {
        p.push_str(&format!("Episode: {}\n", episode_title));
    }
    let clean_desc = strip_html(episode_desc, 800);
    if !clean_desc.is_empty() {
        p.push_str(&format!("Description: {}\n", clean_desc));
    }
    p.push_str(&format!("Total duration: {} ({} seconds)\n\n", format_ts(duration), duration.round() as i32));
    p.push_str("Transcript timeline:\n");
    p.push_str(&condense_transcript_for_chapters(segments, duration, MAX_PROMPT_TRANSCRIPT_CHARS));
    p.push_str("\nReturn JSON with the episode's chapters.");
    p
}

/// Parse a timestamp from JSON: integer/float seconds, or `"MM:SS"` / `"HH:MM:SS"` / `"123.4"`.
pub fn parse_time_value(v: &Value) -> Option<i32> {
    match v {
        Value::Number(n) => n
            .as_i64()
            .map(|i| i as i32)
            .or_else(|| n.as_f64().map(|f| f.round() as i32)),
        Value::String(s) => {
            let s = s.trim();
            if let Ok(f) = s.parse::<f64>() {
                return Some(f.round() as i32);
            }
            let parts: Vec<&str> = s.split(':').collect();
            match parts.as_slice() {
                [h, m, sec] => {
                    let h = h.trim().parse::<f64>().ok()?;
                    let m = m.trim().parse::<f64>().ok()?;
                    let sec = sec.trim().parse::<f64>().ok()?;
                    Some((h * 3600.0 + m * 60.0 + sec).round() as i32)
                }
                [m, sec] => {
                    let m = m.trim().parse::<f64>().ok()?;
                    let sec = sec.trim().parse::<f64>().ok()?;
                    Some((m * 60.0 + sec).round() as i32)
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn clean_chapter_title(raw: &str) -> String {
    let mut s = raw.trim();
    // Strip leading numbering like "1. ", "01 - ", "Chapter 1: ".
    let lower = s.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("chapter ") {
        let digit_len = rest.chars().take_while(|c| c.is_ascii_digit()).count();
        if digit_len > 0 {
            let after = &s["chapter ".len() + digit_len..];
            let trimmed = after.trim_start_matches(|c: char| matches!(c, ':' | '-' | '–' | '.' | ' '));
            if !trimmed.is_empty() {
                s = trimmed;
            }
        }
    }
    let leading_digits = s.chars().take_while(|c| c.is_ascii_digit()).count();
    if leading_digits > 0 && leading_digits <= 3 {
        let rest = &s[leading_digits..];
        if rest.starts_with(". ") || rest.starts_with(") ") || rest.starts_with(" - ") {
            let trimmed = rest.trim_start_matches(|c: char| matches!(c, '.' | ')' | '-' | ' '));
            if !trimmed.is_empty() {
                s = trimmed;
            }
        }
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn parse_and_clean_chapters(reply: &str, duration: f64) -> Vec<EpisodeChapter> {
    let Some(json) = ad_detection_llm::extract_json(reply) else {
        return Vec::new();
    };
    let arr = match &json {
        Value::Object(map) => map.get("chapters").and_then(Value::as_array),
        Value::Array(arr) => Some(arr),
        _ => None,
    };
    let Some(items) = arr else {
        return Vec::new();
    };

    let max_sec = if duration > 0.0 { duration.round() as i32 } else { i32::MAX };
    let mut parsed: Vec<EpisodeChapter> = items
        .iter()
        .filter_map(|item| {
            let start = item
                .get("startTime")
                .or_else(|| item.get("start_time"))
                .or_else(|| item.get("start"))
                .and_then(parse_time_value)?;
            let raw_title = item.get("title").and_then(Value::as_str)?;
            let title = clean_chapter_title(raw_title);
            if title.is_empty() || title.len() > 140 {
                return None;
            }
            let clamped = start.clamp(0, max_sec.saturating_sub(1).max(0));
            Some(EpisodeChapter { startTime: clamped, title, url: None, img: None })
        })
        .collect();

    parsed.sort_by_key(|c| c.startTime);

    // Deduplicate chapters too close together.
    let mut deduped: Vec<EpisodeChapter> = Vec::new();
    for ch in parsed {
        if let Some(prev) = deduped.last() {
            if ch.startTime - prev.startTime < MIN_CHAPTER_GAP_SECONDS {
                continue;
            }
        }
        deduped.push(ch);
    }
    deduped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ffprobe_embedded_chapters() {
        let sample = r#"{
            "chapters": [
                {"id": 0, "start_time": "0.000000", "end_time": "125.4", "tags": {"title": "Intro"}},
                {"id": 1, "start_time": "125.600000", "end_time": "400.0", "tags": {"title": "Deep Dive", "url": "https://example.com"}}
            ]
        }"#;
        let chapters = parse_ffprobe_chapters(sample);
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters[0].startTime, 0);
        assert_eq!(chapters[0].title, "Intro");
        assert_eq!(chapters[1].startTime, 126);
        assert_eq!(chapters[1].title, "Deep Dive");
        assert_eq!(chapters[1].url.as_deref(), Some("https://example.com"));
    }

    #[test]
    fn parses_llm_chapters_with_think_and_string_timestamps() {
        let reply = r#"<think>thinking</think>
        {"chapters": [
            {"startTime": "05:30", "title": "2. Architecture Tradeoffs"},
            {"startTime": 0, "title": "Chapter 1: Welcome & News"},
            {"startTime": 335, "title": "Duplicate Too Close"},
            {"startTime": "01:02:00", "title": "Closing Thoughts"}
        ]}"#;
        let chapters = parse_and_clean_chapters(reply, 4000.0);
        assert_eq!(chapters.len(), 3);
        assert_eq!(chapters[0].startTime, 0);
        assert_eq!(chapters[0].title, "Welcome & News");
        assert_eq!(chapters[1].startTime, 330);
        assert_eq!(chapters[1].title, "Architecture Tradeoffs");
        assert_eq!(chapters[2].startTime, 3720);
        assert_eq!(chapters[2].title, "Closing Thoughts");
    }

    #[test]
    fn condenses_long_transcript_within_budget() {
        let segs: Vec<AiSegment> = (0..300)
            .map(|i| AiSegment {
                start: i as f64 * 12.0,
                end: (i + 1) as f64 * 12.0,
                text: "This is a moderately long podcast sentence about systems engineering and audio.".into(),
            })
            .collect();
        let condensed = condense_transcript_for_chapters(&segs, 3600.0, 4000);
        assert!(condensed.len() <= 4300);
        assert!(condensed.contains("[00:00 | 0s]"));
    }
}
