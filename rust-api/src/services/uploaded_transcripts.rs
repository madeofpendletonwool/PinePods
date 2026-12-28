//! Transcripts users upload for an episode. Generated and feed transcripts belong to the episode
//! and every subscriber sees them; an uploaded one is whatever file a user picked, so only they
//! see it.

use crate::database::DatabasePool;
use crate::error::{AppError, AppResult};
use crate::services::chapters;
use crate::services::feed_transcripts::{clean_text, parse_cues, Parsed};
use crate::services::people::sql::{execute, fetch_optional};
use crate::services::transcription::{render, StoredTranscript, TranscriptFormat};

pub const SOURCE_UPLOAD: &str = "upload";
/// Largest file accepted. Hours of speech with timings come to a few hundred kilobytes.
pub const MAX_BYTES: usize = 5 * 1024 * 1024;

/// Windows-1252 for bytes 0x80-0x9F; the rest of it is Latin-1. NUL marks unassigned bytes.
const CP1252: [char; 32] = [
    '€', '\0', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\0', 'Ž', '\0', '\0', '‘', '’', '“', '”', '•', '–',
    '—', '˜', '™', 'š', '›', 'œ', '\0', 'ž', 'Ÿ',
];

/// The text of a file: UTF-8, UTF-16 with a byte order mark, or else Windows-1252 (which covers
/// Latin-1). None for anything that isn't text.
fn decode(bytes: &[u8]) -> Option<String> {
    let utf16 = |unit: fn([u8; 2]) -> u16| {
        let (units, rest) = bytes[2..].as_chunks::<2>();
        let units: Vec<u16> = units.iter().map(|c| unit(*c)).collect();
        rest.is_empty().then(|| String::from_utf16(&units).ok()).flatten()
    };
    if bytes.starts_with(b"%PDF") || bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"{\\rtf") {
        return None;
    }
    let text = if bytes.starts_with(&[0xFF, 0xFE]) {
        utf16(u16::from_le_bytes)?
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        utf16(u16::from_be_bytes)?
    } else {
        match std::str::from_utf8(bytes) {
            Ok(text) => text.to_string(),
            Err(_) if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) => return None,
            Err(_) => bytes
                .iter()
                .map(|&b| if (0x80..0xA0).contains(&b) { CP1252[usize::from(b) - 0x80] } else { char::from(b) })
                .collect(),
        }
    };
    // Text has no NUL and hardly any other control characters.
    let is_junk = |c: &char| c.is_control() && !matches!(c, '\n' | '\r' | '\t');
    let junk = text.chars().filter(is_junk).count();
    if text.contains('\0') || junk * 500 > text.chars().count() {
        return None;
    }
    Some(text.chars().filter(|c| !is_junk(c) && *c != '\u{feff}').collect())
}

/// Whether a `.txt` file is really SRT or WebVTT: it starts with a header or a timed block.
fn starts_with_cues(text: &str) -> bool {
    let text = text.trim_start();
    text.starts_with("WEBVTT") || text.lines().take(2).any(|l| l.contains("-->")) && !parse_cues(text).segments.is_empty()
}

/// Read an uploaded file. The error is shown to the user.
pub fn read(file_name: &str, bytes: &[u8]) -> Result<Parsed, &'static str> {
    let extension = file_name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    if !matches!(extension.as_str(), "txt" | "vtt" | "srt") {
        return Err("Only .txt, .vtt and .srt files can be uploaded.");
    }
    if bytes.len() > MAX_BYTES {
        return Err("This file is too large. A transcript can be up to 5 MB.");
    }
    let text = decode(bytes).ok_or("This file isn't text, or its encoding isn't supported.")?;
    if extension != "txt" || starts_with_cues(&text) {
        let parsed = parse_cues(&text);
        return if parsed.segments.is_empty() { Err("No subtitles with times were found in this file.") } else { Ok(parsed) };
    }
    // Paragraphs stay apart; times aren't guessed.
    let text = clean_text(&text);
    if text.is_empty() {
        return Err("This file is empty.");
    }
    Ok(Parsed { text, segments: Vec::new() })
}

/// Store the user's transcript for an episode, replacing the one they had.
pub async fn store(db: &DatabasePool, episode_id: i32, user_id: i32, parsed: &Parsed) -> AppResult<()> {
    let segments = (!parsed.segments.is_empty()).then(|| serde_json::to_string(&parsed.segments)).transpose()?;
    let (values, conflict) = match db {
        DatabasePool::MySQL(_) => (
            "?, 'upload', ?, ?, ?, 'complete'",
            "ON DUPLICATE KEY UPDATE TranscriptText = VALUES(TranscriptText), Segments = VALUES(Segments), CreatedAt = CURRENT_TIMESTAMP",
        ),
        _ => (
            "$1, 'upload', $2, $3, $4::jsonb, 'complete'",
            "ON CONFLICT (episodeid, userid) DO UPDATE SET transcripttext = EXCLUDED.transcripttext, segments = EXCLUDED.segments, createdat = CURRENT_TIMESTAMP",
        ),
    };
    let sql = format!(
        r#"INSERT INTO "EpisodeTranscripts" (episodeid, source, userid, transcripttext, segments, status) VALUES ({values}) {conflict}"#
    );
    let stored: AppResult<()> = async {
        // Made from the transcript this one replaces.
        db.delete_summary(episode_id, Some(user_id)).await?;
        db.delete_chapters(episode_id, Some(user_id), chapters::GENERATED).await?;
        db.delete_uploaded_vectors(episode_id, user_id).await?;
        execute!(db, sql, [episode_id, user_id, parsed.text.as_str(), segments]);
        Ok(())
    }
    .await;
    match stored {
        // PostgreSQL's full-text index holds 1 MB of distinct words per transcript.
        Err(AppError::Database(e)) if e.as_database_error().and_then(|d| d.code()).as_deref() == Some("54000") => {
            Err(AppError::bad_request("This transcript has too many different words to be searchable."))
        }
        other => other,
    }
}

/// Remove the user's transcript of an episode; false when there was none.
pub async fn remove(db: &DatabasePool, episode_id: i32, user_id: i32) -> AppResult<bool> {
    db.delete_summary(episode_id, Some(user_id)).await?;
    db.delete_chapters(episode_id, Some(user_id), chapters::GENERATED).await?;
    Ok(execute!(
        db,
        r#"DELETE FROM "EpisodeTranscripts" WHERE episodeid = $1 AND userid = $2 AND source = 'upload'"#,
        [episode_id, user_id]
    ) > 0)
}

/// The transcript this user uploaded for an episode.
pub async fn get(db: &DatabasePool, episode_id: i32, user_id: i32) -> AppResult<Option<StoredTranscript>> {
    let segments = match db {
        DatabasePool::MySQL(_) => "CAST(segments AS CHAR)",
        _ => "segments::text",
    };
    Ok(fetch_optional!(
        db,
        format!(
            r#"SELECT transcripttext AS transcripttext, {segments} AS segmentstext FROM "EpisodeTranscripts"
               WHERE episodeid = $1 AND userid = $2 AND source = 'upload'"#
        ),
        [episode_id, user_id],
        |r| StoredTranscript {
            source: SOURCE_UPLOAD.to_string(),
            language: None,
            model: None,
            status: "complete".to_string(),
            full_text: r.opt_str("transcripttext")?,
            segments: r.opt_str("segmentstext")?,
        }
    ))
}

/// The user's transcript for the transcript view: SRT, or plain text when it has no times.
pub async fn content(db: &DatabasePool, episode_id: i32, user_id: i32) -> AppResult<Option<String>> {
    let Some(stored) = get(db, episode_id, user_id).await? else { return Ok(None) };
    let format = if stored.segments.is_some() { TranscriptFormat::Srt } else { TranscriptFormat::Txt };
    render(stored, format).map_err(|e| AppError::internal(&e))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRT: &str = "1\n00:00:01,000 --> 00:00:04,000\nCaf\u{e9} \u{2019}s open\n";

    #[test]
    fn reads_the_usual_encodings() {
        let utf16 = |big: bool| -> Vec<u8> {
            let bytes = |u: u16| if big { u.to_be_bytes() } else { u.to_le_bytes() };
            std::iter::once(0xFEFF).chain(SRT.encode_utf16()).flat_map(bytes).collect()
        };
        let windows: Vec<u8> = SRT.chars().map(|c| if c == '\u{2019}' { 0x92 } else { c as u8 }).collect();
        let bom = [&[0xEF, 0xBB, 0xBF], SRT.as_bytes()].concat();
        for (name, file) in [("utf-8", SRT.as_bytes().to_vec()), ("bom", bom), ("le", utf16(false)), ("be", utf16(true)), ("1252", windows)] {
            let p = read("a.SRT", &file).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(p.segments.len(), 1, "{name}");
            assert_eq!(p.text, "Caf\u{e9} \u{2019}s open", "{name}");
        }
    }

    #[test]
    fn refuses_files_that_are_not_text() {
        for file in [
            &b"%PDF-1.7 text"[..],
            b"PK\x03\x04word",
            b"{\\rtf1 text}",
            b"hello\0world",
            b"\xFF\xFEa",                // half a UTF-16 unit
            b"\xFF\xFE\x00\xD8a\x00",     // a lone surrogate
            b"\xFF\xFE\x00\x00a\x00\x00\x00", // UTF-32
            b"\xEF\xBB\xBFcaf\xE9",
            b"\x89PNG\r\n\x1a\n",
            b"\xFF\xFB\x90\x64\x81\x8d",
            b"\x01\x02\x03\x04 abc",
        ] {
            assert!(read("a.txt", file).is_err(), "{file:?}");
        }
        let long = format!("one\u{b} stray control character. {}", "words ".repeat(200));
        assert!(read("a.txt", long.as_bytes()).is_ok());
    }

    #[test]
    fn needs_a_known_extension_and_content() {
        assert!(read("a.pdf", b"text").is_err());
        assert!(read("transcript", b"text").is_err());
        assert!(read("a.txt", b"  \n ").is_err());
        assert!(read("a.vtt", b"WEBVTT\n\njust words").is_err());
        assert!(read("a.srt", b"just words").is_err());
        assert!(read("a.txt", &vec![b'a'; MAX_BYTES + 1]).is_err());
    }

    #[test]
    fn plain_text_stays_text_and_misnamed_subtitles_keep_their_times() {
        let p = read("a.txt", b"Ann: <b>hi</b> & bye\r\n\r\nBob: 1 --> 2\r\n").unwrap();
        assert_eq!(p.text, "Ann: <b>hi</b> & bye\nBob: 1 --> 2");
        assert!(p.segments.is_empty());
        assert_eq!(read("a.vtt.txt", b"WEBVTT\n\n00:01.000 --> 00:02.000\nHi\n").unwrap().segments[0].start, 1.0);
        assert_eq!(read("a.txt", SRT.as_bytes()).unwrap().segments.len(), 1);
    }

    #[test]
    fn bad_times_are_skipped() {
        let vtt = "WEBVTT\n\nNaN:00.000 --> 00:02.000\nA\n\ninf:00 --> 00:03.000\nB\n\n-1:00.000 --> 00:02.000\nC\n\n00:09.000 --> 00:02.000\nD\n";
        let p = read("a.vtt", vtt.as_bytes()).unwrap();
        assert_eq!(p.segments.len(), 1);
        assert_eq!((p.segments[0].start, p.segments[0].end), (9.0, 9.0));
    }
}
