//! Transcripts that feeds publish (`podcast:transcript`), stored so they can be searched like
//! generated ones. A scheduled job fetches the transcripts of episodes that don't have one stored
//! yet, newest first, a batch at a time.

use std::sync::LazyLock;

use futures::StreamExt;
use regex::Regex;
use serde::Serialize;
use sqlx::Row;
use tracing::{debug, info};

use crate::database::dialect::dialect_match;
use crate::database::DatabasePool;
use crate::error::AppResult;
use crate::services::podcasting2::Transcript;

pub const SOURCE_FEED: &str = "feed";
/// Episodes fetched per run.
const BATCH: i64 = 60;
const CONCURRENCY: usize = 4;
const MAX_BYTES: usize = 8 * 1024 * 1024;
/// A transcript that couldn't be fetched or read is tried again after this many days.
const RETRY_DAYS: i64 = 7;
/// Podcasting 2.0 JSON transcripts are often one segment per word; words are joined into
/// segments of about this length.
const JOIN_SECONDS: f64 = 10.0;

/// A timed piece of a transcript, stored in `EpisodeTranscripts.Segments` (same shape as
/// generated transcripts).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub text: String,
    /// Publisher-supplied speaker label, when one unambiguous label covers the segment.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Parsed {
    pub text: String,
    pub segments: Vec<Segment>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Format {
    Cues,
    Json,
    Html,
    Plain,
}

fn format_of(mime: Option<&str>, body: &str) -> Format {
    let mime = mime.unwrap_or("").to_ascii_lowercase();
    if mime.contains("vtt") || mime.contains("srt") || mime.contains("subrip") {
        return Format::Cues;
    }
    if mime.contains("json") {
        return Format::Json;
    }
    if mime.contains("html") {
        return Format::Html;
    }
    let head = body.trim_start_matches('\u{feff}').trim_start();
    if head.starts_with("WEBVTT") || body.contains("-->") {
        Format::Cues
    } else if head.starts_with('{') {
        Format::Json
    } else if mime.contains("text/plain") {
        Format::Plain
    } else if head.starts_with('<') {
        Format::Html
    } else {
        Format::Plain
    }
}

/// Which of an episode's transcripts to store: timed formats first.
pub fn pick(transcripts: &[Transcript]) -> Option<&Transcript> {
    let rank = |t: &Transcript| {
        let m = t.mime_type.as_deref().unwrap_or("").to_ascii_lowercase();
        if m.contains("vtt") {
            0
        } else if m.contains("srt") || m.contains("subrip") {
            1
        } else if m.contains("json") {
            2
        } else if m.contains("html") {
            3
        } else {
            4
        }
    };
    let document = |t: &Transcript| {
        let m = t.mime_type.as_deref().unwrap_or("").to_ascii_lowercase();
        m.contains("pdf") || m.contains("msword") || m.contains("officedocument")
    };
    transcripts.iter().filter(|t| t.url.starts_with("http") && !document(t)).min_by_key(|t| rank(t))
}

/// Read a transcript file (SRT, WebVTT, Podcasting 2.0 JSON, HTML or plain text).
pub fn parse(mime: Option<&str>, body: &str) -> Option<Parsed> {
    // A PDF or another binary file, whatever the feed calls it.
    if body.starts_with("%PDF") || body.contains('\0') {
        return None;
    }
    let parsed = match format_of(mime, body) {
        Format::Cues => parse_cues(body),
        Format::Json => parse_json(body).unwrap_or_else(|| Parsed { text: clean_text(body), segments: vec![] }),
        Format::Html => Parsed { text: html_text(body), segments: vec![] },
        Format::Plain => Parsed { text: clean_text(body), segments: vec![] },
    };
    (!parsed.text.trim().is_empty()).then_some(parsed)
}

static VOICE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<v(?:\.[^\s>]+)*\s+([^>]+)>").unwrap());
static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]*>").unwrap());
static BLOCK_TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)</?(p|div|br|li|h[1-6]|tr|section|article)\b[^>]*>").unwrap());
static SCRIPT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<(script|style)\b.*?</(script|style)>").unwrap());

fn decode_entities(s: &str) -> String {
    s.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

pub(crate) fn clean_text(s: &str) -> String {
    s.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
}

fn html_text(body: &str) -> String {
    let no_script = SCRIPT.replace_all(body, " ");
    let breaks = BLOCK_TAG.replace_all(&no_script, "\n");
    clean_text(&decode_entities(&TAG.replace_all(&breaks, " ")))
}

/// A cue may repeat a voice label, but different voices cannot be represented by
/// one segment-level speaker. Keep those cues unlabelled rather than guessing.
fn cue_speaker(cue: &str) -> Option<String> {
    let mut voices = VOICE.captures_iter(cue)
        .map(|c| decode_entities(&c[1]).trim().to_string())
        .filter(|s| !s.is_empty());
    let first = voices.next()?;
    voices.all(|v| v == first).then_some(first)
}

/// `HH:MM:SS,mmm`, `HH:MM:SS.mmm` or `MM:SS.mmm` -> seconds.
fn timestamp(s: &str) -> Option<f64> {
    let s = s.trim().replace(',', ".");
    let parts: Vec<&str> = s.split(':').collect();
    let (h, m, sec) = match parts.as_slice() {
        [h, m, s] => (h.parse::<f64>().ok()?, m.parse::<f64>().ok()?, s.parse::<f64>().ok()?),
        [m, s] => (0.0, m.parse::<f64>().ok()?, s.parse::<f64>().ok()?),
        _ => return None,
    };
    let seconds = h * 3600.0 + m * 60.0 + sec;
    (seconds.is_finite() && seconds >= 0.0).then_some(seconds)
}

/// SRT and WebVTT: blocks separated by blank lines, each with a `start --> end` line.
pub(crate) fn parse_cues(body: &str) -> Parsed {
    let body = body.trim_start_matches('\u{feff}').replace("\r\n", "\n").replace('\r', "\n");
    let mut segments = Vec::new();
    for block in body.split("\n\n") {
        let mut lines = block.lines().skip_while(|l| !l.contains("-->"));
        let Some(timing) = lines.next() else { continue };
        let mut sides = timing.split("-->");
        let Some(start) = sides.next().and_then(timestamp) else { continue };
        // WebVTT cue settings follow the end time.
        let end = sides
            .next()
            .and_then(|s| s.split_whitespace().next())
            .and_then(timestamp)
            .unwrap_or(start)
            .max(start);
        let cue = lines.collect::<Vec<_>>().join("\n");
        let speaker = cue_speaker(&cue);
        let text = cue.lines().map(|l| decode_entities(&TAG.replace_all(l, "")).trim().to_string()).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ");
        if !text.is_empty() {
            segments.push(Segment { start, end, text, speaker });
        }
    }
    let text = segments.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join("\n");
    Parsed { text, segments }
}

/// Podcasting 2.0 JSON: `{"segments": [{"startTime", "endTime", "body", "speaker"}]}`.
fn parse_json(body: &str) -> Option<Parsed> {
    let v: serde_json::Value = serde_json::from_str(body.trim_start_matches('\u{feff}')).ok()?;
    let raw = v.get("segments")?.as_array()?;
    let mut segments: Vec<Segment> = Vec::new();
    let mut current: Option<(Segment, Option<String>)> = None;
    for s in raw {
        let text = s.get("body").and_then(|b| b.as_str()).unwrap_or("").trim().to_string();
        if text.is_empty() {
            continue;
        }
        let start = s.get("startTime").and_then(|t| t.as_f64()).unwrap_or(0.0);
        let end = s.get("endTime").and_then(|t| t.as_f64()).unwrap_or(start);
        let speaker = s.get("speaker").and_then(|t| t.as_str()).map(str::to_string);
        match current.as_mut() {
            Some((seg, spk)) if *spk == speaker && start - seg.start < JOIN_SECONDS && !ends_sentence(&seg.text) => {
                seg.text.push(' ');
                seg.text.push_str(&text);
                seg.end = end;
            }
            _ => {
                if let Some((seg, _)) = current.take() {
                    segments.push(seg);
                }
                current = Some((Segment { start, end, text, speaker: speaker.clone() }, speaker));
            }
        }
    }
    if let Some((seg, _)) = current {
        segments.push(seg);
    }
    let text = segments.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join("\n");
    Some(Parsed { text, segments })
}

fn ends_sentence(s: &str) -> bool {
    s.ends_with(['.', '?', '!'])
}

// ---------------------------------------------------------------------------------------------
// Storing
// ---------------------------------------------------------------------------------------------

/// Episodes whose feed transcript is due, newest first: the links are stored, the podcast is
/// followed and `transcriptdue` has come. `transcriptdue` is set by `apply_feed_tags` and kept
/// on retries, so this never reads `EpisodeTranscripts`.
const DUE_SQL: &str = r#"
    SELECT e.episodeid AS episodeid, e.transcriptsjson AS transcriptsjson FROM "Episodes" e
    WHERE e.transcriptdue IS NOT NULL AND e.transcriptdue <= $1
      AND e.transcriptsjson IS NOT NULL AND e.feedid IS NOT NULL
      AND EXISTS (SELECT 1 FROM "Podcasts" p WHERE p.feedid = e.feedid)
    ORDER BY e.episodepubdate DESC LIMIT $2
"#;

async fn due(db: &DatabasePool) -> AppResult<Vec<(i32, String)>> {
    let now = chrono::Utc::now().naive_utc();
    Ok(dialect_match!(db, {
        pg(pool) => {
            let rows = q::query(DUE_SQL)
                .bind(now)
                .bind(BATCH)
                .fetch_all(pool)
                .await?;
            let mut out = Vec::with_capacity(rows.len());
            for r in rows {
                out.push((r.try_get::<i32, _>("episodeid")?, r.try_get::<String, _>("transcriptsjson")?));
            }
            out
        },
        mysql(pool) => {
            let sql = crate::services::people::sql::my(DUE_SQL);
            let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
                .bind(now)
                .bind(BATCH)
                .fetch_all(pool)
                .await?;
            let mut out = Vec::with_capacity(rows.len());
            for r in rows {
                out.push((r.try_get::<i32, _>("episodeid")?, r.try_get::<String, _>("transcriptsjson")?));
            }
            out
        },
    }))
}

/// Replace the episode's feed transcript with `parsed`, or record a failed fetch. A failed fetch
/// keeps a complete transcript already stored; either way the next try is `RETRY_DAYS` away,
/// unless the links changed while fetching (the due mark then stays as `apply_feed_tags` set it).
/// `fetched_json` is the `transcriptsjson` the fetch used.
pub async fn store(
    db: &DatabasePool,
    episode_id: i32,
    fetched_json: &str,
    language: Option<&str>,
    parsed: Option<&Parsed>,
) -> AppResult<()> {
    let status = if parsed.is_some() { "complete" } else { "failed" };
    let text = parsed.map(|p| p.text.as_str());
    let segments = parsed
        .filter(|p| !p.segments.is_empty())
        .map(|p| serde_json::to_string(&p.segments).unwrap_or_else(|_| "[]".into()));
    let language = language.map(|l| l.chars().take(20).collect::<String>());
    let retry_at = chrono::Utc::now().naive_utc() + chrono::Duration::days(RETRY_DAYS);
    dialect_match!(db, {
        pg(pool) => {
            let mut tx = q::begin(pool).await?;
            if parsed.is_some() {
                q::query(r#"DELETE FROM "EpisodeTranscripts" WHERE episodeid = $1 AND source = 'feed'"#)
                    .bind(episode_id)
                    .execute(&mut *tx)
                    .await?;
                q::query(r#"
                    INSERT INTO "EpisodeTranscripts" (episodeid, source, language, transcripttext, segments, status)
                    VALUES ($1, 'feed', $2, $3, $4::jsonb, $5)
                "#)
                .bind(episode_id)
                .bind(language)
                .bind(text)
                .bind(segments)
                .bind(status)
                .execute(&mut *tx)
                .await?;
                q::query(r#"UPDATE "Episodes" SET transcriptdue = NULL WHERE episodeid = $1 AND transcriptsjson = $2"#)
                    .bind(episode_id)
                    .bind(fetched_json)
                    .execute(&mut *tx)
                    .await?;
            } else {
                let complete: i64 = q::query_scalar(
                    r#"SELECT COUNT(*) FROM "EpisodeTranscripts" WHERE episodeid = $1 AND source = 'feed' AND status = 'complete'"#,
                )
                .bind(episode_id)
                .fetch_one(&mut *tx)
                .await?;
                q::query(r#"DELETE FROM "EpisodeTranscripts" WHERE episodeid = $1 AND source = 'feed' AND status <> 'complete'"#)
                    .bind(episode_id)
                    .execute(&mut *tx)
                    .await?;
                if complete == 0 {
                    q::query(r#"
                        INSERT INTO "EpisodeTranscripts" (episodeid, source, language, transcripttext, segments, status)
                        VALUES ($1, 'feed', $2, $3, $4::jsonb, $5)
                    "#)
                    .bind(episode_id)
                    .bind(language)
                    .bind(text)
                    .bind(segments)
                    .bind(status)
                    .execute(&mut *tx)
                    .await?;
                }
                q::query(r#"UPDATE "Episodes" SET transcriptdue = $3 WHERE episodeid = $1 AND transcriptsjson = $2"#)
                    .bind(episode_id)
                    .bind(fetched_json)
                    .bind(retry_at)
                    .execute(&mut *tx)
                    .await?;
            }
            tx.commit().await?;
        },
        mysql(pool) => {
            let mut tx = pool.begin().await?;
            if parsed.is_some() {
                sqlx::query("DELETE FROM EpisodeTranscripts WHERE EpisodeID = ? AND Source = 'feed'")
                    .bind(episode_id)
                    .execute(&mut *tx)
                    .await?;
                sqlx::query("
                    INSERT INTO EpisodeTranscripts (EpisodeID, Source, Language, TranscriptText, Segments, Status)
                    VALUES (?, 'feed', ?, ?, ?, ?)
                ")
                .bind(episode_id)
                .bind(language)
                .bind(text)
                .bind(segments)
                .bind(status)
                .execute(&mut *tx)
                .await?;
                sqlx::query("UPDATE Episodes SET TranscriptDue = NULL WHERE EpisodeID = ? AND TranscriptsJSON = ?")
                    .bind(episode_id)
                    .bind(fetched_json)
                    .execute(&mut *tx)
                    .await?;
            } else {
                let complete: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM EpisodeTranscripts WHERE EpisodeID = ? AND Source = 'feed' AND Status = 'complete'",
                )
                .bind(episode_id)
                .fetch_one(&mut *tx)
                .await?;
                sqlx::query("DELETE FROM EpisodeTranscripts WHERE EpisodeID = ? AND Source = 'feed' AND Status <> 'complete'")
                    .bind(episode_id)
                    .execute(&mut *tx)
                    .await?;
                if complete == 0 {
                    sqlx::query("
                        INSERT INTO EpisodeTranscripts (EpisodeID, Source, Language, TranscriptText, Segments, Status)
                        VALUES (?, 'feed', ?, ?, ?, ?)
                    ")
                    .bind(episode_id)
                    .bind(language)
                    .bind(text)
                    .bind(segments)
                    .bind(status)
                    .execute(&mut *tx)
                    .await?;
                }
                sqlx::query("UPDATE Episodes SET TranscriptDue = ? WHERE EpisodeID = ? AND TranscriptsJSON = ?")
                    .bind(retry_at)
                    .bind(episode_id)
                    .bind(fetched_json)
                    .execute(&mut *tx)
                    .await?;
            }
            tx.commit().await?;
        },
    });
    Ok(())
}

async fn fetch(url: &str) -> Result<String, String> {
    crate::services::url_guard::ensure_safe_public_url_async(url).await?;
    let mut resp = crate::services::http::feed_client()
        .get(url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?;
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_BYTES {
            return Err("transcript is too large".into());
        }
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/// Fetch and read one episode's feed transcript: its language and text, None when there's no
/// usable transcript.
async fn fetch_transcript(episode_id: i32, transcripts_json: &str) -> (Option<String>, Option<Parsed>) {
    let transcripts: Vec<Transcript> = serde_json::from_str(transcripts_json).unwrap_or_default();
    let Some(t) = pick(&transcripts) else { return (None, None) };
    match fetch(&t.url).await {
        Ok(body) => (t.language.clone(), parse(t.mime_type.as_deref(), &body)),
        Err(e) => {
            debug!("Feed transcript for episode {} not fetched from {}: {}", episode_id, t.url, e);
            (None, None)
        }
    }
}

/// Fetch and store one episode's feed transcript now, unless that has been tried or it has none.
pub async fn store_now(db: &DatabasePool, episode_id: i32) -> AppResult<()> {
    let links = dialect_match!(db, {
        pg(pool) => {
            q::query_scalar::<Option<String>>(r#"
                SELECT e.transcriptsjson FROM "Episodes" e WHERE e.episodeid = $1 AND NOT EXISTS (
                    SELECT 1 FROM "EpisodeTranscripts" t WHERE t.episodeid = e.episodeid AND t.source = 'feed')
            "#)
            .bind(episode_id)
            .fetch_optional(pool)
            .await?
        },
        mysql(pool) => {
            sqlx::query_scalar::<_, Option<String>>("
                SELECT e.TranscriptsJSON FROM Episodes e WHERE e.EpisodeID = ? AND NOT EXISTS (
                    SELECT 1 FROM EpisodeTranscripts t WHERE t.EpisodeID = e.EpisodeID AND t.Source = 'feed')
            ")
            .bind(episode_id)
            .fetch_optional(pool)
            .await?
        },
    });
    if let Some(links) = links.flatten() {
        let (language, parsed) = fetch_transcript(episode_id, &links).await;
        store(db, episode_id, &links, language.as_deref(), parsed.as_ref()).await?;
    }
    Ok(())
}

/// After restoring a backup from before `transcriptdue` existed, mark what is still missing a
/// complete feed transcript due, as migration 177 does. Only rows with a NULL mark are touched.
pub async fn backfill_due(db: &DatabasePool) -> AppResult<()> {
    dialect_match!(db, {
        pg(pool) => {
            q::query(r#"
                UPDATE "Episodes" SET transcriptdue = COALESCE(
                    (SELECT MAX(t.createdat) + INTERVAL '7 days' FROM "EpisodeTranscripts" t
                     WHERE t.episodeid = "Episodes".episodeid AND t.source = 'feed' AND t.status = 'failed'),
                    NOW())
                WHERE transcriptdue IS NULL AND transcriptsjson IS NOT NULL AND feedid IS NOT NULL
                  AND NOT EXISTS (
                      SELECT 1 FROM "EpisodeTranscripts" t
                      WHERE t.episodeid = "Episodes".episodeid AND t.source = 'feed' AND t.status = 'complete')
            "#)
            .execute(pool)
            .await?;
        },
        sqlite(pool) => {
            sqlx::query(r#"
                UPDATE "Episodes" SET transcriptdue = COALESCE(
                    (SELECT strftime('%Y-%m-%d %H:%M:%f', MAX(t.createdat), '+7 days') FROM "EpisodeTranscripts" t
                     WHERE t.episodeid = "Episodes".episodeid AND t.source = 'feed' AND t.status = 'failed'),
                    strftime('%Y-%m-%d %H:%M:%f', 'now'))
                WHERE transcriptdue IS NULL AND transcriptsjson IS NOT NULL AND feedid IS NOT NULL
                  AND NOT EXISTS (
                      SELECT 1 FROM "EpisodeTranscripts" t
                      WHERE t.episodeid = "Episodes".episodeid AND t.source = 'feed' AND t.status = 'complete')
            "#)
            .execute(pool)
            .await?;
        },
        mysql(pool) => {
            sqlx::query(r#"
                UPDATE Episodes SET TranscriptDue = COALESCE(
                    (SELECT DATE_ADD(MAX(t.CreatedAt), INTERVAL 7 DAY) FROM EpisodeTranscripts t
                     WHERE t.EpisodeID = Episodes.EpisodeID AND t.Source = 'feed' AND t.Status = 'failed'),
                    NOW())
                WHERE TranscriptDue IS NULL AND TranscriptsJSON IS NOT NULL AND FeedID IS NOT NULL
                  AND NOT EXISTS (
                      SELECT 1 FROM EpisodeTranscripts t
                      WHERE t.EpisodeID = Episodes.EpisodeID AND t.Source = 'feed' AND t.Status = 'complete')
            "#)
            .execute(pool)
            .await?;
        },
    });
    Ok(())
}

/// The scheduled run: store the next batch of feed transcripts. Fetches run in parallel; the
/// writes one at a time, so concurrent replace-by-episode deletes don't deadlock on MariaDB.
pub async fn run_due(db: &DatabasePool) -> AppResult<()> {
    let due = due(db).await?;
    if due.is_empty() {
        return Ok(());
    }
    let mut fetched = futures::stream::iter(due)
        .map(|(id, json)| async move {
            let fetched = fetch_transcript(id, &json).await;
            (id, json, fetched)
        })
        .buffer_unordered(CONCURRENCY);
    let (mut seen, mut stored) = (0, 0);
    while let Some((id, json, (language, parsed))) = fetched.next().await {
        store(db, id, &json, language.as_deref(), parsed.as_ref()).await?;
        seen += 1;
        stored += usize::from(parsed.is_some());
    }
    if stored > 0 {
        info!("Stored {} of {} feed transcripts", stored, seen);
    } else {
        debug!("No feed transcripts stored ({} tried)", seen);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_files_that_are_not_text() {
        assert_eq!(parse(Some("application/pdf"), "%PDF-1.7\n1 0 obj"), None);
        assert_eq!(parse(Some("text/plain"), "PK\u{3}\u{4}\0\0word/document.xml"), None);
        let link = |url: &str, mime: &str| -> Transcript {
            serde_json::from_value(serde_json::json!({ "url": url, "mime_type": mime, "type": mime })).unwrap()
        };
        let links = [link("https://e.com/a.pdf", "application/pdf"), link("https://e.com/a.txt", "text/plain")];
        assert_eq!(pick(&links).map(|t| t.url.as_str()), Some("https://e.com/a.txt"));
        assert!(pick(&links[..1]).is_none());
    }

    #[test]
    fn reads_srt() {
        let srt = "1\r\n00:00:01,000 --> 00:00:04,500\r\nHello <i>there</i>\r\nfriend\r\n\r\n2\r\n01:02:03,250 --> 01:02:05,000\r\nSecond &amp; last\r\n";
        let p = parse(Some("application/srt"), srt).unwrap();
        assert_eq!(p.segments, vec![
            Segment { start: 1.0, end: 4.5, text: "Hello there friend".into(), speaker: None },
            Segment { start: 3723.25, end: 3725.0, text: "Second & last".into(), speaker: None },
        ]);
        assert_eq!(p.text, "Hello there friend\nSecond & last");
    }

    #[test]
    fn reads_webvtt_with_speakers_settings_and_notes() {
        let vtt = "\u{feff}WEBVTT\n\nNOTE made by hand\n\nintro\n00:05.000 --> 00:07.000 align:start\n<v Ann>Hi all</v>\n\n00:01:00.000 --> 00:01:02.000\nBye\n";
        let p = parse(Some("text/vtt"), vtt).unwrap();
        assert_eq!(p.segments.len(), 2);
        assert_eq!(p.segments[0], Segment { start: 5.0, end: 7.0, text: "Hi all".into(), speaker: Some("Ann".into()) });
        assert_eq!(p.segments[1].start, 60.0);
    }

    #[test]
    fn joins_word_level_json_into_sentences() {
        let json = r#"{"version":"1.0.0","segments":[
            {"speaker":"A","startTime":0.0,"endTime":0.4,"body":"Hello"},
            {"speaker":"A","startTime":0.4,"endTime":0.9,"body":"world."},
            {"speaker":"A","startTime":1.0,"endTime":1.3,"body":"Next"},
            {"speaker":"B","startTime":1.3,"endTime":1.6,"body":"Other"}
        ]}"#;
        let p = parse(Some("application/json"), json).unwrap();
        let texts: Vec<&str> = p.segments.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts, vec!["Hello world.", "Next", "Other"]);
        assert_eq!(p.segments[0].end, 0.9);
        assert_eq!(p.segments.iter().map(|s| s.speaker.as_deref()).collect::<Vec<_>>(), vec![Some("A"), Some("A"), Some("B")]);
    }

    #[test]
    fn speaker_is_optional_in_stored_segment_json() {
        let p = parse(Some("application/json"), r#"{"segments":[{"startTime":0,"endTime":1,"body":"Unlabelled"}]}"#).unwrap();
        let json = serde_json::to_value(&p.segments[0]).unwrap();
        assert_eq!(json, serde_json::json!({"start":0.0,"end":1.0,"text":"Unlabelled"}));
    }

    #[test]
    fn reads_voice_classes_and_does_not_assign_a_multi_voice_cue_to_one_speaker() {
        let vtt = "WEBVTT\n\n00:00.000 --> 00:02.000\n<v.interview Ann &amp; Bob>Hello</v>\n\n00:02.000 --> 00:04.000\n<v Ann>First</v>\n<v Bob>Second</v>\n";
        let p = parse(Some("text/vtt"), vtt).unwrap();
        assert_eq!(p.segments[0].speaker.as_deref(), Some("Ann & Bob"));
        assert_eq!(p.segments[1].speaker, None);
        assert_eq!(p.segments[1].text, "First Second");
        let json = serde_json::to_value(&p.segments[0]).unwrap();
        assert_eq!(json["speaker"], "Ann & Bob");
    }

    #[test]
    fn reads_html_and_plain_text_without_timings() {
        let html = "<html><style>p{}</style><p>First&nbsp;line</p><p>Second</p></html>";
        let p = parse(Some("text/html"), html).unwrap();
        assert_eq!(p.text, "First line\nSecond");
        assert!(p.segments.is_empty());
        assert_eq!(parse(Some("text/plain"), "  just words \n\n more ").unwrap().text, "just words\nmore");
        assert!(parse(Some("text/plain"), "   \n ").is_none());
    }

    #[test]
    fn sniffs_unlabelled_files() {
        assert_eq!(format_of(None, "WEBVTT\n"), Format::Cues);
        assert_eq!(format_of(Some("application/octet-stream"), "1\n00:00:01,000 --> 00:00:02,000\nx"), Format::Cues);
        assert_eq!(format_of(None, "{\"segments\":[]}"), Format::Json);
        assert_eq!(format_of(None, "<p>x</p>"), Format::Html);
    }

    /// These queries run often, and without their index they read every episode or transcript.
    #[tokio::test]
    async fn frequent_queries_use_their_index_on_sqlite() {
        use crate::database::{dialect::translate, podcasts::HAS_VIDEO_SQL};
        let mut db = <sqlx::SqliteConnection as sqlx::Connection>::connect("sqlite::memory:").await.unwrap();
        sqlx::raw_sql(include_str!("../../../database_functions/sqlite_baseline.sql")).execute(&mut db).await.unwrap();
        for (sql, index) in [
            (DUE_SQL, "USING INDEX idx_episodes_transcriptdue"),
            (&format!(r#"SELECT {HAS_VIDEO_SQL} FROM "Podcasts""#), "INDEX idx_episodes_feedid_video"),
            (crate::services::ad_detection::DETECTED_SQL, "USING COVERING INDEX idx_episode_transcripts_complete_duration"),
        ] {
            let rows = sqlx::raw_sql(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {}", translate(sql))))
                .fetch_all(&mut db)
                .await
                .unwrap();
            let plan: Vec<String> = rows.iter().map(|r| r.try_get("detail").unwrap()).collect();
            assert!(plan.iter().any(|p| p.contains(index)), "{index}: {plan:?}");
        }
    }

    #[test]
    fn picks_timed_formats_first() {
        let t = |m: &str| Transcript { url: format!("https://x/{m}"), mime_type: Some(m.into()), language: None, rel: None };
        let all = vec![t("text/html"), t("application/json"), t("application/x-subrip"), t("text/vtt")];
        assert_eq!(pick(&all).unwrap().mime_type.as_deref(), Some("text/vtt"));
        assert_eq!(pick(&all[..2]).unwrap().mime_type.as_deref(), Some("application/json"));
        assert!(pick(&[Transcript { url: "ftp://x".into(), mime_type: None, language: None, rel: None }]).is_none());
    }
}
