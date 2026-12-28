//! Transcription pipeline (#726): turns a downloaded episode's audio into a stored transcript
//! by calling the optional `pinepods-ai` sidecar or an admin-configured OpenAI-compatible server
//! (`transcription_openai`), then persisting the result into `EpisodeTranscripts`.
//!
//! Transcripts are content-level (per episode, deduped across users). The row's `Status` tracks
//! the async lifecycle (`running` → `complete`/`failed`) so a queue view can surface progress.

use crate::database::DatabasePool;
use crate::services::media::MediaRef;
use crate::services::shared_videos::{self, Work};
use crate::services::auto_processing::{self, Wanted, When};
use crate::services::{ai_client, ai_settings, audio_processing, transcription_openai};
use crate::error::AppResult;
use crate::services::people::sql::{execute, fetch_optional};
use serde::Serialize;
use sqlx::Row;
use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};
use tracing::{debug, warn};
use crate::database::dialect::dialect_match;

pub const SOURCE_GENERATED: &str = "generated";

/// Episodes and videos this process is transcribing right now.
fn in_flight() -> &'static Mutex<HashSet<MediaRef>> {
    static S: OnceLock<Mutex<HashSet<MediaRef>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Removes the episode from [`in_flight`] when the transcription ends.
struct InFlightGuard(MediaRef);
impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if let Ok(mut set) = in_flight().lock() {
            set.remove(&self.0);
        }
    }
}

/// Mark transcriptions left running by a previous process as failed. Nothing survives a
/// restart, so without this they would block a new run until they go stale.
pub async fn fail_interrupted(db_pool: &DatabasePool) -> Result<u64, String> {
    let n = dialect_match!(db_pool, {
        pg(pool) => q::query(
            r#"UPDATE "EpisodeTranscripts" SET status = 'failed' WHERE source = $1 AND status IN ('running','pending')"#,
        )
        .bind(SOURCE_GENERATED)
        .execute(pool)
        .await
        .map_err(|e| e.to_string())?
        .rows_affected(),
        mysql(pool) => sqlx::query(
            "UPDATE EpisodeTranscripts SET Status = 'failed' WHERE Source = ? AND Status IN ('running','pending')",
        )
        .bind(SOURCE_GENERATED)
        .execute(pool)
        .await
        .map_err(|e| e.to_string())?
        .rows_affected(),
    });
    Ok(n)
}

/// A stored transcript as served to clients.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct StoredTranscript {
    pub source: String,
    pub language: Option<String>,
    pub model: Option<String>,
    pub status: String,
    pub full_text: Option<String>,
    /// Raw JSON string of `[{start,end,text}]` segments, or null.
    pub segments: Option<String>,
}

/// Whether a generated transcript already exists OR is in progress for the episode. Used to skip
/// redundant work (and to avoid two triggers racing to transcribe the same episode). A job still
/// `running` after 12 hours is hung and no longer counts.
pub async fn has_complete_transcript(db_pool: &DatabasePool, media: MediaRef) -> bool {
    dialect_match!(db_pool, {
        pg(pool) => q::query(
            r#"SELECT 1 FROM "EpisodeTranscripts" WHERE (episodeid = $1 OR videoid = $2) AND source = $3
               AND (status = 'complete' OR (status IN ('running','pending') AND createdat > NOW() - INTERVAL '12 hours')) LIMIT 1"#,
        )
        .bind(media.episode_id())
        .bind(media.video_id())
        .bind(SOURCE_GENERATED)
        .fetch_optional(pool)
        .await
        .map(|r| r.is_some())
        .unwrap_or(false),
        mysql(pool) => sqlx::query(
            "SELECT 1 FROM EpisodeTranscripts WHERE (EpisodeID = ? OR VideoID = ?) AND Source = ?
             AND (Status = 'complete' OR (Status IN ('running','pending') AND CreatedAt > NOW() - INTERVAL 12 HOUR)) LIMIT 1",
        )
        .bind(media.episode_id())
        .bind(media.video_id())
        .bind(SOURCE_GENERATED)
        .fetch_optional(pool)
        .await
        .map(|r| r.is_some())
        .unwrap_or(false),
    })
}

/// Delete any prior generated transcript rows for an episode (so re-runs don't accumulate).
async fn clear_generated(db_pool: &DatabasePool, media: MediaRef) -> Result<(), String> {
    dialect_match!(db_pool, {
        pg(pool) => {
            q::query(r#"DELETE FROM "EpisodeTranscripts" WHERE (episodeid = $1 OR videoid = $2) AND source = $3"#)
                .bind(media.episode_id())
                .bind(media.video_id())
                .bind(SOURCE_GENERATED)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
        },
        mysql(pool) => {
            sqlx::query("DELETE FROM EpisodeTranscripts WHERE (EpisodeID = ? OR VideoID = ?) AND Source = ?")
                .bind(media.episode_id())
                .bind(media.video_id())
                .bind(SOURCE_GENERATED)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
        },
    });
    Ok(())
}

/// Insert a `running` placeholder row and return its id, so a queue view can show in-progress work.
async fn insert_running(db_pool: &DatabasePool, media: MediaRef) -> Result<i64, String> {
    let id = dialect_match!(db_pool, {
        pg(pool) => {
            let row = q::query(r#"
                INSERT INTO "EpisodeTranscripts" (episodeid, videoid, source, status)
                VALUES ($1, $2, $3, 'running') RETURNING transcriptid
            "#)
            .bind(media.episode_id())
            .bind(media.video_id())
            .bind(SOURCE_GENERATED)
            .fetch_one(pool)
            .await
            .map_err(|e| e.to_string())?;
            row.try_get::<i32, _>("transcriptid").map_err(|e| e.to_string())? as i64
        },
        mysql(pool) => {
            let res = sqlx::query(
                "INSERT INTO EpisodeTranscripts (EpisodeID, VideoID, Source, Status) VALUES (?, ?, ?, 'running')",
            )
            .bind(media.episode_id())
            .bind(media.video_id())
            .bind(SOURCE_GENERATED)
            .execute(pool)
            .await
            .map_err(|e| e.to_string())?;
            res.last_insert_id() as i64
        },
    });
    Ok(id)
}

/// Fill in a completed transcript for a previously-inserted running row.
async fn complete_row(
    db_pool: &DatabasePool,
    transcript_id: i64,
    language: &str,
    model: &str,
    full_text: &str,
    segments_json: &str,
    audio: &AudioCopy,
) -> Result<(), String> {
    dialect_match!(db_pool, {
        pg(pool) => {
            q::query(r#"
                UPDATE "EpisodeTranscripts"
                SET language = $1, model = $2, transcripttext = $3, segments = $4::jsonb, status = 'complete',
                    audiofingerprint = $5, audioduration = $6, audiosource = $7
                WHERE transcriptid = $8
            "#)
            .bind(language)
            .bind(model)
            .bind(full_text)
            .bind(segments_json)
            .bind(&audio.fingerprint)
            .bind(audio.duration)
            .bind(&audio.source)
            .bind(transcript_id as i32)
            .execute(pool)
            .await
            .map_err(|e| e.to_string())?;
        },
        mysql(pool) => {
            sqlx::query(r#"
                UPDATE EpisodeTranscripts
                SET Language = ?, Model = ?, TranscriptText = ?, Segments = ?, Status = 'complete',
                    AudioFingerprint = ?, AudioDuration = ?, AudioSource = ?
                WHERE TranscriptID = ?
            "#)
            .bind(language)
            .bind(model)
            .bind(full_text)
            .bind(segments_json)
            .bind(&audio.fingerprint)
            .bind(audio.duration)
            .bind(&audio.source)
            .bind(transcript_id)
            .execute(pool)
            .await
            .map_err(|e| e.to_string())?;
        },
    });
    Ok(())
}

async fn fail_row(db_pool: &DatabasePool, transcript_id: i64) {
    dialect_match!(db_pool, {
        pg(pool) => {
            let _ = q::query(r#"UPDATE "EpisodeTranscripts" SET status = 'failed' WHERE transcriptid = $1"#)
                .bind(transcript_id as i32)
                .execute(pool)
                .await;
        },
        mysql(pool) => {
            let _ = sqlx::query("UPDATE EpisodeTranscripts SET Status = 'failed' WHERE TranscriptID = ?")
                .bind(transcript_id)
                .execute(pool)
                .await;
        },
    })
}

/// Temp directory (under the shared downloads mount so the AI sidecar can read it) for audio we
/// fetch only to transcribe and then delete.

/// Download an episode's audio to a temp file under the shared downloads mount, so transcription
/// works even when the user hasn't downloaded the episode. Returns the temp path; caller deletes it.
async fn fetch_episode_audio_temp(db_pool: &DatabasePool, episode_id: i32) -> Result<String, String> {
    // Episode URL + optional feed auth.
    let (url, feed_url, username, password) = dialect_match!(db_pool, {
        pg(pool) => {
            let row = q::query(r#"
                SELECT e.episodeurl, p.feedurl, p.username, p.password
                FROM "Episodes" e JOIN "Podcasts" p ON e.feedid = p.feedid
                WHERE e.episodeid = $1 LIMIT 1
            "#)
            .bind(episode_id)
            .fetch_one(pool)
            .await
            .map_err(|e| e.to_string())?;
            (
                row.try_get::<String, _>("episodeurl").map_err(|e| e.to_string())?,
                row.try_get::<String, _>("feedurl").map_err(|e| e.to_string())?,
                row.try_get::<Option<String>, _>("username").ok().flatten(),
                row.try_get::<Option<String>, _>("password").ok().flatten(),
            )
        },
        mysql(pool) => {
            let row = sqlx::query("
                SELECT e.EpisodeURL, p.FeedURL, p.Username, p.Password
                FROM Episodes e JOIN Podcasts p ON e.FeedID = p.FeedID
                WHERE e.EpisodeID = ? LIMIT 1
            ")
            .bind(episode_id)
            .fetch_one(pool)
            .await
            .map_err(|e| e.to_string())?;
            (
                row.try_get::<String, _>("EpisodeURL").map_err(|e| e.to_string())?,
                row.try_get::<String, _>("FeedURL").map_err(|e| e.to_string())?,
                row.try_get::<Option<String>, _>("Username").ok().flatten(),
                row.try_get::<Option<String>, _>("Password").ok().flatten(),
            )
        },
    });

    // SSRF guard: enclosure URLs come from attacker-controlled feeds.
    crate::services::url_guard::ensure_safe_public_url_async(&url)
        .await
        .map_err(|reason| format!("refusing to fetch episode URL: {}", reason))?;

    std::fs::create_dir_all(crate::paths::transcribe_tmp_dir())
        .map_err(|e| format!("failed to create temp dir: {}", e))?;
    let tmp_path = format!("{}/{}.mp3", crate::paths::transcribe_tmp_dir(), episode_id);

    let client = crate::services::url_guard::guarded_client()
        .build()
        .map_err(|e| e.to_string())?;
    let mut req = client
        .get(&url)
        .header("User-Agent", "PinePods/1.0")
        .header("Accept", "*/*");
    if let Some((u, p)) = crate::services::http::feed_credentials_for(&url, &feed_url, username.as_deref(), password.as_deref()) {
        req = req.basic_auth(u, Some(p));
    }
    let mut resp = req.send().await.map_err(|e| format!("download failed: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("download returned {}", resp.status()));
    }
    crate::services::tasks::ensure_episode_file(&resp).map_err(|e| e.to_string())?;
    let mut file = std::fs::File::create(&tmp_path).map_err(|e| e.to_string())?;
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        std::io::Write::write_all(&mut file, &chunk).map_err(|e| e.to_string())?;
    }
    Ok(tmp_path)
}

/// The copy of an episode's audio a transcript (and the ad times found in it) was made from.
#[derive(Debug, Clone, Default, Serialize, utoipa::ToSchema)]
pub struct AudioCopy {
    /// [`audio_processing::audio_fingerprint`] of the file, when known.
    pub fingerprint: Option<String>,
    /// Decoded length in seconds.
    pub duration: Option<f64>,
    /// `download` (a server download) or `stream` (fetched from the feed just for this).
    pub source: Option<String>,
}

pub const AUDIO_SOURCE_DOWNLOAD: &str = "download";
pub const AUDIO_SOURCE_STREAM: &str = "stream";

/// The audio copy behind the episode's completed generated transcript, if there is one.
pub async fn analyzed_audio(db_pool: &DatabasePool, media: MediaRef) -> Option<AudioCopy> {
    dialect_match!(db_pool, {
        pg(pool) => q::query(r#"
            SELECT audiofingerprint, audioduration, audiosource FROM "EpisodeTranscripts"
            WHERE (episodeid = $1 OR videoid = $2) AND source = $3 AND status = 'complete'
            ORDER BY createdat DESC LIMIT 1
        "#)
        .bind(media.episode_id())
        .bind(media.video_id())
        .bind(SOURCE_GENERATED)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .map(|r| AudioCopy {
            fingerprint: r.try_get("audiofingerprint").ok().flatten(),
            duration: r.try_get("audioduration").ok().flatten(),
            source: r.try_get("audiosource").ok().flatten(),
        }),
        mysql(pool) => sqlx::query(r#"
            SELECT AudioFingerprint, AudioDuration, AudioSource FROM EpisodeTranscripts
            WHERE (EpisodeID = ? OR VideoID = ?) AND Source = ? AND Status = 'complete'
            ORDER BY CreatedAt DESC LIMIT 1
        "#)
        .bind(media.episode_id())
        .bind(media.video_id())
        .bind(SOURCE_GENERATED)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .map(|r| AudioCopy {
            fingerprint: r.try_get("AudioFingerprint").ok().flatten(),
            duration: r.try_get("AudioDuration").ok().flatten(),
            source: r.try_get("AudioSource").ok().flatten(),
        }),
    })
}

/// Transcribe one episode or video via the configured backend and persist the result.
///
/// `force` re-runs even if a complete transcript already exists. Audio comes from a server
/// download when there is one (`prefer_user`'s first), since that is the copy users play; with no
/// download it is fetched from the feed to a temp file and removed afterward. A video's audio is
/// fetched into the shared YouTube download every subscriber plays. Ad times found on a different
/// copy are cleared, as dynamically inserted ads move between copies.
pub async fn transcribe_episode(
    db_pool: &DatabasePool,
    media: MediaRef,
    force: bool,
    prefer_user: Option<i32>,
    mut on_progress: impl FnMut(ai_client::JobProgress),
) -> Result<(), String> {
    if !ai_client::transcription_active(db_pool).await {
        return Err("AI features are off or transcription is not configured".to_string());
    }
    if !force && has_complete_transcript(db_pool, media).await {
        debug!("{} already transcribed; skipping", media);
        return Ok(());
    }
    {
        let mut set = in_flight().lock().map_err(|_| "in-flight lock poisoned".to_string())?;
        if !set.insert(media) {
            if force {
                return Err("This episode is already being transcribed.".to_string());
            }
            debug!("{} transcription already in progress; skipping", media);
            return Ok(());
        }
    }
    // Released before a failure is recorded, so a retry started on seeing it isn't skipped.
    let guard = InFlightGuard(media);

    let _turn = match media {
        MediaRef::Video(id) => shared_videos::turn(db_pool, id, Work::Transcript).await.map_err(|e| e.to_string())?,
        MediaRef::Episode(_) => None,
    };
    let (file_path, is_temp, fingerprint, source) = match media {
        MediaRef::Video(id) => {
            if !force && shared_videos::copy_transcript(db_pool, id).await.map_err(|e| e.to_string())? {
                debug!("{} was already transcribed for another subscriber", media);
                crate::services::ad_detection::maybe_detect_ads_after_transcript(db_pool.clone(), media, false);
                return Ok(());
            }
            (audio_processing::fetch_video_audio(db_pool, id).await?, false, None, AUDIO_SOURCE_DOWNLOAD)
        }
        MediaRef::Episode(id) => {
            let downloads = audio_processing::episode_downloads(db_pool, id).await?;
            let download = prefer_user
                .and_then(|u| downloads.iter().find(|d| d.user_id == u))
                .or_else(|| downloads.first());
            match download {
                Some(d) => (
                    d.path.clone(),
                    false,
                    audio_processing::download_fingerprint(db_pool, d, id).await,
                    AUDIO_SOURCE_DOWNLOAD,
                ),
                None => {
                    let tmp = fetch_episode_audio_temp(db_pool, id).await?;
                    let fp = audio_processing::audio_fingerprint(&tmp).await.ok();
                    (tmp, true, fp, AUDIO_SOURCE_STREAM)
                }
            }
        }
    };

    if let (MediaRef::Episode(id), true) = (media, is_temp) {
        crate::services::chapters::read_from_file(db_pool, id, &file_path).await;
    }

    let previous = analyzed_audio(db_pool, media).await;
    clear_generated(db_pool, media).await?;
    let transcript_id = insert_running(db_pool, media).await?;

    let result = match ai_settings::asr_route(db_pool).await {
        ai_settings::AiRoute::Sidecar => {
            // Use the admin-configured whisper model (AISettings), falling back to the sidecar default.
            let model = ai_settings::transcription_model(db_pool).await;
            ai_client::transcribe(&file_path, None, Some(&model), on_progress).await
        }
        _ => match ai_settings::remote_asr(db_pool).await {
            Ok(asr) => {
                let remote = |fraction| on_progress(ai_client::JobProgress { fraction, waiting: false });
                transcription_openai::transcribe(&file_path, &asr, remote).await
            }
            Err(e) => Err(e),
        },
    };
    if is_temp {
        let _ = std::fs::remove_file(&file_path); // best-effort cleanup
    }
    match result {
        Ok(result) => {
            let segments_json = serde_json::to_string(
                &result
                    .segments
                    .iter()
                    .map(|s| serde_json::json!({ "start": s.start, "end": s.end, "text": s.text }))
                    .collect::<Vec<_>>(),
            )
            .unwrap_or_else(|_| "[]".to_string());
            let audio = AudioCopy {
                fingerprint,
                duration: (result.duration > 0.0).then_some(result.duration),
                source: Some(source.to_string()),
            };
            complete_row(db_pool, transcript_id, &result.language, &result.model, &result.text, &segments_json, &audio).await?;
            debug!("Stored transcript for {} ({} segments, {} copy)", media, result.segments.len(), source);

            // Ads found on another copy don't line up with this one: drop them and detect again.
            let same_copy = media.is_video() || matches!((&previous, &audio.fingerprint), (Some(p), Some(fp)) if p.fingerprint.as_deref() == Some(fp.as_str()));
            let mut redetect = false;
            if !same_copy {
                redetect = crate::services::ad_detection::clear_ad_segments(db_pool, media).await?;
            }
            // Chain ad detection if a subscriber opted in, or ads had been found before (safe
            // against the ad path's own transcription trigger via an in-flight guard).
            crate::services::ad_detection::maybe_detect_ads_after_transcript(db_pool.clone(), media, redetect);
            Ok(())
        }
        Err(e) => {
            drop(guard);
            fail_row(db_pool, transcript_id).await;
            Err(e)
        }
    }
}

/// Read the stored generated transcript for an episode, if any. A job still `running` after 12
/// hours was cut off by a restart and reads as `failed`, so it can be started again.
pub async fn get_episode_transcript(
    db_pool: &DatabasePool,
    media: MediaRef,
) -> Result<Option<StoredTranscript>, String> {
    let transcript = dialect_match!(db_pool, {
        pg(pool) => q::query(r#"
            SELECT source, language, model, transcripttext, segments::text AS segments_text,
                   CASE WHEN status IN ('running','pending') AND createdat < NOW() - INTERVAL '12 hours'
                        THEN 'failed' ELSE status END AS status
            FROM "EpisodeTranscripts"
            WHERE (episodeid = $1 OR videoid = $2) AND source = $3
            ORDER BY createdat DESC LIMIT 1
        "#)
        .bind(media.episode_id())
        .bind(media.video_id())
        .bind(SOURCE_GENERATED)
        .fetch_optional(pool)
        .await
        .map_err(|e| e.to_string())?
        .map(|r| StoredTranscript {
            source: r.try_get("source").unwrap_or_default(),
            language: r.try_get("language").ok(),
            model: r.try_get("model").ok(),
            status: r.try_get("status").unwrap_or_default(),
            full_text: r.try_get("transcripttext").ok(),
            segments: r.try_get("segments_text").ok(),
        }),
        mysql(pool) => sqlx::query(r#"
            SELECT Source, Language, Model, TranscriptText, Segments,
                   CASE WHEN Status IN ('running','pending') AND CreatedAt < NOW() - INTERVAL 12 HOUR
                        THEN 'failed' ELSE Status END AS Status
            FROM EpisodeTranscripts
            WHERE (EpisodeID = ? OR VideoID = ?) AND Source = ?
            ORDER BY CreatedAt DESC LIMIT 1
        "#)
        .bind(media.episode_id())
        .bind(media.video_id())
        .bind(SOURCE_GENERATED)
        .fetch_optional(pool)
        .await
        .map_err(|e| e.to_string())?
        .map(|r| StoredTranscript {
            source: r.try_get("Source").unwrap_or_default(),
            language: r.try_get("Language").ok(),
            model: r.try_get("Model").ok(),
            status: r.try_get("Status").unwrap_or_default(),
            full_text: r.try_get("TranscriptText").ok(),
            segments: r.try_get("Segments").ok(),
        }),
    });
    Ok(transcript)
}

/// A seconds value as a cue timestamp `HH:MM:SS<sep>mmm` (`,` for SRT, `.` for WebVTT).
fn cue_timestamp(seconds: f64, sep: char) -> String {
    let ms_total = (seconds.max(0.0) * 1000.0).round() as i64;
    let ms = ms_total % 1000;
    let s = (ms_total / 1000) % 60;
    let m = (ms_total / 60_000) % 60;
    let h = ms_total / 3_600_000;
    format!("{:02}:{:02}:{:02}{}{:03}", h, m, s, sep, ms)
}

/// File formats a generated transcript can be downloaded as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum TranscriptFormat {
    Srt,
    Vtt,
    Txt,
}

impl TranscriptFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Srt => "srt",
            Self::Vtt => "vtt",
            Self::Txt => "txt",
        }
    }

    pub fn content_type(self) -> &'static str {
        match self {
            Self::Srt => "application/x-subrip; charset=utf-8",
            Self::Vtt => "text/vtt; charset=utf-8",
            Self::Txt => "text/plain; charset=utf-8",
        }
    }
}

/// The finished generated transcript for an episode as a file in `format`.
/// None while there is no finished transcript.
pub async fn export_episode_transcript(
    db_pool: &DatabasePool,
    media: MediaRef,
    format: TranscriptFormat,
) -> Result<Option<String>, String> {
    match get_episode_transcript(db_pool, media).await? {
        Some(t) if t.status == "complete" => render(t, format),
        _ => Ok(None),
    }
}

/// A stored transcript as a file in `format`; None when it doesn't have what the format needs.
pub fn render(stored: StoredTranscript, format: TranscriptFormat) -> Result<Option<String>, String> {
    let segments: Vec<serde_json::Value> = match stored.segments.as_deref() {
        Some(json) => serde_json::from_str(json).map_err(|e| e.to_string())?,
        None => Vec::new(),
    };
    let cues = segments.iter().map(|seg| {
        let start = seg.get("start").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let end = seg.get("end").and_then(|v| v.as_f64()).unwrap_or(start);
        let text = seg.get("text").and_then(|v| v.as_str()).unwrap_or("").trim();
        // An arrow in the words would read as a timing line.
        (start, end, text.replace("-->", "->"))
    });

    Ok(Some(match format {
        TranscriptFormat::Srt => {
            if segments.is_empty() {
                return Ok(None);
            }
            cues.enumerate()
                .map(|(i, (start, end, text))| {
                    format!("{}\n{} --> {}\n{}\n\n", i + 1, cue_timestamp(start, ','), cue_timestamp(end, ','), text)
                })
                .collect()
        }
        TranscriptFormat::Vtt => {
            if segments.is_empty() {
                return Ok(None);
            }
            let mut vtt = String::from("WEBVTT\n\n");
            for (start, end, text) in cues {
                vtt.push_str(&format!("{} --> {}\n{}\n\n", cue_timestamp(start, '.'), cue_timestamp(end, '.'), text));
            }
            vtt
        }
        TranscriptFormat::Txt => match stored.full_text.filter(|t| !t.trim().is_empty()) {
            Some(text) => format!("{}\n", text.trim()),
            None if !segments.is_empty() => cues.map(|(_, _, text)| text).collect::<Vec<String>>().join("\n") + "\n",
            None => return Ok(None),
        },
    }))
}

/// The finished generated transcript for an episode as SRT, for the in-app transcript view.
pub async fn get_episode_transcript_srt(
    db_pool: &DatabasePool,
    media: MediaRef,
) -> Result<Option<String>, String> {
    export_episode_transcript(db_pool, media, TranscriptFormat::Srt).await
}

/// Update a podcast's auto-transcribe opt-in (owner-scoped, like the silence-trim setter), and
/// whether its automatic transcripts and ad detection are only for queued episodes; `None` keeps
/// that.
pub async fn set_auto_transcribe(
    db_pool: &DatabasePool,
    podcast_id: i32,
    user_id: i32,
    enabled: bool,
    queued_only: Option<bool>,
) -> AppResult<()> {
    execute!(
        db_pool,
        r#"UPDATE "Podcasts" SET autotranscribe = $1, autoqueuedonly = COALESCE($2, autoqueuedonly)
           WHERE podcastid = $3 AND userid = $4"#,
        [enabled, queued_only, podcast_id, user_id]
    );
    Ok(())
}

/// A podcast's auto-transcribe setting, and whether it is only for queued episodes.
pub async fn get_auto_transcribe(db_pool: &DatabasePool, podcast_id: i32) -> AppResult<(bool, bool)> {
    Ok(fetch_optional!(
        db_pool,
        r#"SELECT autotranscribe AS enabled, autoqueuedonly AS queuedonly FROM "Podcasts" WHERE podcastid = $1"#,
        [podcast_id],
        |r| (r.flag("enabled")?, r.flag("queuedonly")?)
    )
    .unwrap_or_default())
}

/// What automatic processing the settings ask for; nothing when they can't be read.
async fn wanted(db_pool: &DatabasePool, media: MediaRef, when: When) -> Wanted {
    auto_processing::wanted(db_pool, media, when).await.unwrap_or_else(|e| {
        warn!("Reading automatic processing settings for {} failed: {}", media, e);
        Wanted::default()
    })
}

/// Auto-transcribe hook for a newly arrived episode or video. When an opted-in subscription also
/// auto-downloads and the episode is `downloading` (not when only the newest are kept and it isn't
/// one), this waits for the download instead ([`after_download`]), so the transcript and ad times
/// come from the copy that gets played.
pub fn maybe_transcribe_new_episode(db_pool: DatabasePool, media: MediaRef, downloading: bool) {
    tokio::spawn(async move {
        if !ai_client::transcription_active(&db_pool).await {
            return;
        }
        let wanted = wanted(&db_pool, media, When::Arrived).await;
        if wanted.transcribe && !(wanted.auto_download && downloading) {
            let job = || transcribe_episode(&db_pool, media, false, None, |_| {});
            if let Err(e) = ai_client::retry_if_interrupted(job).await {
                warn!("Auto-transcription failed for {}: {}", media, e);
            }
        }
    });
}

/// Hook run when a user's server download finishes. Transcribes it if the settings ask for that and
/// it has no transcript yet, and redoes the transcript (and ad times) on this download when the
/// existing one came from a copy that no longer exists on the server, e.g. a one-off stream with
/// other ads.
pub fn after_download(db_pool: DatabasePool, media: MediaRef, user_id: i32) {
    tokio::spawn(async move {
        let Some(force) = plan_after_download(&db_pool, media).await else { return };
        let job = || transcribe_episode(&db_pool, media, force, Some(user_id), |_| {});
        if let Err(e) = ai_client::retry_if_interrupted(job).await {
            warn!("Transcription after download failed for {}: {}", media, e);
        }
    });
}

/// Whether a finished server download is to be transcribed: `Some(true)` replaces the transcript
/// there is.
pub async fn plan_after_download(db_pool: &DatabasePool, media: MediaRef) -> Option<bool> {
    if !ai_client::transcription_active(db_pool).await {
        return None;
    }
    let opted_in = wanted(db_pool, media, When::Now).await.transcribe;
    let Some(copy) = analyzed_audio(db_pool, media).await else {
        return opted_in.then_some(false);
    };
    // Every copy of a video is the same.
    let MediaRef::Episode(episode_id) = media else { return None };
    if !opted_in && !crate::services::ad_detection::has_ad_segments(db_pool, media).await {
        return None;
    }
    let downloads = audio_processing::episode_downloads(db_pool, episode_id).await.unwrap_or_default();
    for d in &downloads {
        let fp = audio_processing::download_fingerprint(db_pool, d, episode_id).await;
        if fp.is_some() && fp == copy.fingerprint {
            return None; // this download is that copy, or another user's download still is
        }
    }
    Some(true)
}
