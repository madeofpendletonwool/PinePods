//! Transcription pipeline (#726): turns a downloaded episode's audio into a stored transcript
//! by calling the optional `pinepods-ai` sidecar or an admin-configured OpenAI-compatible server
//! (`transcription_openai`), then persisting the result into `EpisodeTranscripts`.
//!
//! Transcripts are content-level (per episode, deduped across users). The row's `Status` tracks
//! the async lifecycle (`running` → `complete`/`failed`) so a queue view can surface progress.

use crate::database::DatabasePool;
use crate::services::{ai_client, ai_settings, audio_processing, transcription_openai};
use serde::Serialize;
use sqlx::Row;
use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};
use tracing::{debug, warn};
use crate::database::dialect::dialect_match;

pub const SOURCE_GENERATED: &str = "generated";

/// Episodes this process is transcribing right now.
fn in_flight() -> &'static Mutex<HashSet<i32>> {
    static S: OnceLock<Mutex<HashSet<i32>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Removes the episode from [`in_flight`] when the transcription ends.
struct InFlightGuard(i32);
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
async fn has_complete_transcript(db_pool: &DatabasePool, episode_id: i32) -> bool {
    dialect_match!(db_pool, {
        pg(pool) => q::query(
            r#"SELECT 1 FROM "EpisodeTranscripts" WHERE episodeid = $1 AND source = $2
               AND (status = 'complete' OR (status IN ('running','pending') AND createdat > NOW() - INTERVAL '12 hours')) LIMIT 1"#,
        )
        .bind(episode_id)
        .bind(SOURCE_GENERATED)
        .fetch_optional(pool)
        .await
        .map(|r| r.is_some())
        .unwrap_or(false),
        mysql(pool) => sqlx::query(
            "SELECT 1 FROM EpisodeTranscripts WHERE EpisodeID = ? AND Source = ?
             AND (Status = 'complete' OR (Status IN ('running','pending') AND CreatedAt > NOW() - INTERVAL 12 HOUR)) LIMIT 1",
        )
        .bind(episode_id)
        .bind(SOURCE_GENERATED)
        .fetch_optional(pool)
        .await
        .map(|r| r.is_some())
        .unwrap_or(false),
    })
}

/// Delete any prior generated transcript rows for an episode (so re-runs don't accumulate).
async fn clear_generated(db_pool: &DatabasePool, episode_id: i32) -> Result<(), String> {
    dialect_match!(db_pool, {
        pg(pool) => {
            q::query(r#"DELETE FROM "EpisodeTranscripts" WHERE episodeid = $1 AND source = $2"#)
                .bind(episode_id)
                .bind(SOURCE_GENERATED)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
        },
        mysql(pool) => {
            sqlx::query("DELETE FROM EpisodeTranscripts WHERE EpisodeID = ? AND Source = ?")
                .bind(episode_id)
                .bind(SOURCE_GENERATED)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
        },
    });
    Ok(())
}

/// Insert a `running` placeholder row and return its id, so a queue view can show in-progress work.
async fn insert_running(db_pool: &DatabasePool, episode_id: i32) -> Result<i64, String> {
    let id = dialect_match!(db_pool, {
        pg(pool) => {
            let row = q::query(r#"
                INSERT INTO "EpisodeTranscripts" (episodeid, source, status)
                VALUES ($1, $2, 'running') RETURNING transcriptid
            "#)
            .bind(episode_id)
            .bind(SOURCE_GENERATED)
            .fetch_one(pool)
            .await
            .map_err(|e| e.to_string())?;
            row.try_get::<i32, _>("transcriptid").map_err(|e| e.to_string())? as i64
        },
        mysql(pool) => {
            let res = sqlx::query("INSERT INTO EpisodeTranscripts (EpisodeID, Source, Status) VALUES (?, ?, 'running')")
                .bind(episode_id)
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

/// Sanitize a podcast or episode title into a filesystem-safe component matching `tasks.rs`.
fn safe_filename_part(raw: &str) -> String {
    raw.chars()
        .map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' { c } else { '_' })
        .collect::<String>()
        .trim()
        .to_string()
}

struct AutoDownload {
    path: String,
    fingerprint: Option<String>,
    /// `(episode_id, user_id)` if this call freshly downloaded & inserted a `DownloadedEpisodes` row
    /// (cleaned up if transcription fails so retries don't reuse corrupt/failed audio).
    created_for: Option<(i32, i32)>,
}

/// Remove an auto-downloaded file and its `DownloadedEpisodes` row if transcription failed.
async fn cleanup_failed_auto_download(db_pool: &DatabasePool, episode_id: i32, user_id: i32, path: &str) {
    let _ = std::fs::remove_file(path);
    dialect_match!(db_pool, {
        pg(pool) => {
            let _ = q::query(r#"DELETE FROM "DownloadedEpisodes" WHERE episodeid = $1 AND userid = $2"#)
                .bind(episode_id)
                .bind(user_id)
                .execute(pool)
                .await;
        },
        mysql(pool) => {
            let _ = sqlx::query("DELETE FROM DownloadedEpisodes WHERE EpisodeID = ? AND UserID = ?")
                .bind(episode_id)
                .bind(user_id)
                .execute(pool)
                .await;
        },
    });
}

/// Download an episode straight into the server downloads directory and record it in
/// `DownloadedEpisodes`, so transcription, ad detection, and playback all share the exact same
/// audio bytes (avoiding DAI drift between streamed and analyzed copies).
///
/// Returns `Ok(None)` when server downloads are disabled by the administrator so the caller can
/// fall back to a temporary file.
async fn ensure_episode_download(
    db_pool: &DatabasePool,
    episode_id: i32,
    prefer_user: Option<i32>,
) -> Result<Option<AutoDownload>, String> {
    let (url, feed_url, title, podcast_name, pub_date, podcast_owner, username, password) = dialect_match!(db_pool, {
        pg(pool) => {
            let row = q::query(r#"
                SELECT e.episodeurl, p.feedurl, e.episodetitle, p.podcastname, e.episodepubdate,
                       p.userid, p.username, p.password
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
                row.try_get::<String, _>("episodetitle").map_err(|e| e.to_string())?,
                row.try_get::<String, _>("podcastname").map_err(|e| e.to_string())?,
                row.try_get::<Option<chrono::NaiveDateTime>, _>("episodepubdate").ok().flatten(),
                row.try_get::<i32, _>("userid").map_err(|e| e.to_string())?,
                row.try_get::<Option<String>, _>("username").ok().flatten(),
                row.try_get::<Option<String>, _>("password").ok().flatten(),
            )
        },
        mysql(pool) => {
            let row = sqlx::query("
                SELECT e.EpisodeURL, p.FeedURL, e.EpisodeTitle, p.PodcastName, e.EpisodePubDate,
                       p.UserID, p.Username, p.Password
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
                row.try_get::<String, _>("EpisodeTitle").map_err(|e| e.to_string())?,
                row.try_get::<String, _>("PodcastName").map_err(|e| e.to_string())?,
                row.try_get::<Option<chrono::NaiveDateTime>, _>("EpisodePubDate").ok().flatten(),
                row.try_get::<i32, _>("UserID").map_err(|e| e.to_string())?,
                row.try_get::<Option<String>, _>("Username").ok().flatten(),
                row.try_get::<Option<String>, _>("Password").ok().flatten(),
            )
        },
    });

    if let Some(raw) = url.strip_prefix("local://") {
        let resolved = crate::handlers::local_podcast::validate_local_media_path(raw)
            .map_err(|e| e.to_string())?;
        let path = resolved.to_string_lossy().to_string();
        let fp = audio_processing::audio_fingerprint(&path).await.ok();
        return Ok(Some(AutoDownload { path, fingerprint: fp, created_for: None }));
    }

    if !db_pool.download_status().await.unwrap_or(false) {
        return Ok(None);
    }

    let owner_user = prefer_user.unwrap_or(podcast_owner);
    let safe_podcast = safe_filename_part(&podcast_name);
    let safe_episode = safe_filename_part(&title);
    let download_dir = std::path::Path::new(&crate::paths::downloads_dir()).join(&safe_podcast);
    std::fs::create_dir_all(&download_dir)
        .map_err(|e| format!("failed to create download directory: {}", e))?;

    let pub_date_str = pub_date
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| chrono::Utc::now().format("%Y-%m-%d").to_string());
    let filename = format!("{}_{}_{}_{}.mp3", pub_date_str, safe_episode, owner_user, episode_id);
    let file_path = download_dir.join(&filename);
    let path_str = file_path.to_string_lossy().to_string();

    let reused = audio_processing::reuse_download(db_pool, episode_id, owner_user, &file_path).await;
    if reused.is_none() {
        crate::services::url_guard::ensure_safe_public_url_async(&url)
            .await
            .map_err(|reason| format!("refusing to fetch episode URL: {}", reason))?;

        let client = crate::services::url_guard::guarded_client()
            .build()
            .map_err(|e| e.to_string())?;
        let mut req = client
            .get(&url)
            .header("User-Agent", "PinePods/1.0")
            .header("Accept", "*/*");
        if let Some((u, p)) = crate::services::http::feed_credentials_for(
            &url,
            &feed_url,
            username.as_deref(),
            password.as_deref(),
        ) {
            req = req.basic_auth(u, Some(p));
        }
        let mut resp = req.send().await.map_err(|e| format!("download failed: {}", e))?;
        if !resp.status().is_success() {
            return Err(format!("download returned {}", resp.status()));
        }
        if let Some(ct) = resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()) {
            let ct = ct.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
            if ct == "text/html" || ct == "application/xhtml+xml" {
                return Err(format!("episode URL returned a web page ({})", ct));
            }
        }
        let part_path = download_dir.join(format!(".{}.part", filename));
        let write_result: Result<(), String> = async {
            let mut file = std::fs::File::create(&part_path).map_err(|e| e.to_string())?;
            while let Some(chunk) = resp.chunk().await.map_err(|e| format!("download failed: {}", e))? {
                std::io::Write::write_all(&mut file, &chunk).map_err(|e| e.to_string())?;
            }
            drop(file);
            std::fs::rename(&part_path, &file_path).map_err(|e| e.to_string())?;
            Ok(())
        }
        .await;
        if let Err(e) = write_result {
            let _ = std::fs::remove_file(&part_path);
            return Err(e);
        }
    }

    let file_size = tokio::fs::metadata(&file_path)
        .await
        .map(|m| m.len() as i64)
        .unwrap_or(0);

    let already_recorded = db_pool
        .check_downloaded(owner_user, episode_id, false)
        .await
        .unwrap_or(false);
    let mut created_for = None;
    if !already_recorded {
        let insert_res: Result<(), sqlx::Error> = dialect_match!(db_pool, {
            pg(pool) => q::query(r#"
                INSERT INTO "DownloadedEpisodes" (userid, episodeid, downloadedsize, downloadedlocation)
                VALUES ($1, $2, $3, $4)
            "#)
            .bind(owner_user)
            .bind(episode_id)
            .bind(file_size)
            .bind(&path_str)
            .execute(pool)
            .await
            .map(|_| ()),
            mysql(pool) => sqlx::query(
                "INSERT INTO DownloadedEpisodes (UserID, EpisodeID, DownloadedSize, DownloadedLocation) VALUES (?, ?, ?, ?)"
            )
            .bind(owner_user)
            .bind(episode_id)
            .bind(file_size)
            .bind(&path_str)
            .execute(pool)
            .await
            .map(|_| ()),
        });
        if let Err(e) = insert_res {
            warn!("Could not record auto-download for episode {} (user {}): {}", episode_id, owner_user, e);
        } else if reused.is_none() {
            created_for = Some((episode_id, owner_user));
        }
    }

    let fingerprint = match reused {
        Some((_, fp)) => fp,
        None => audio_processing::audio_fingerprint(&path_str).await.ok(),
    };
    if let Some(fp) = &fingerprint {
        if let Err(e) = audio_processing::set_download_fingerprint(db_pool, episode_id, owner_user, fp).await {
            warn!("Could not store fingerprint for auto-downloaded episode {}: {}", episode_id, e);
        }
    }

    Ok(Some(AutoDownload { path: path_str, fingerprint, created_for }))
}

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
pub async fn analyzed_audio(db_pool: &DatabasePool, episode_id: i32) -> Option<AudioCopy> {
    dialect_match!(db_pool, {
        pg(pool) => q::query(r#"
            SELECT audiofingerprint, audioduration, audiosource FROM "EpisodeTranscripts"
            WHERE episodeid = $1 AND source = $2 AND status = 'complete'
            ORDER BY createdat DESC LIMIT 1
        "#)
        .bind(episode_id)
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
            WHERE EpisodeID = ? AND Source = ? AND Status = 'complete'
            ORDER BY CreatedAt DESC LIMIT 1
        "#)
        .bind(episode_id)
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

/// Transcribe one episode via the configured backend and persist the result.
///
/// `force` re-runs even if a complete transcript already exists. Audio comes from a server
/// download when there is one (`prefer_user`'s first), since that is the copy users play; with no
/// download it is fetched from the feed to a temp file and removed afterward. Ad times found on a
/// different copy are cleared, as dynamically inserted ads move between copies.
pub async fn transcribe_episode(
    db_pool: &DatabasePool,
    episode_id: i32,
    force: bool,
    prefer_user: Option<i32>,
    on_progress: impl FnMut(f64),
) -> Result<(), String> {
    if !ai_client::transcription_active(db_pool).await {
        return Err("AI features are off or transcription is not configured".to_string());
    }
    if !force && has_complete_transcript(db_pool, episode_id).await {
        debug!("Episode {} already transcribed; skipping", episode_id);
        return Ok(());
    }
    {
        let mut set = in_flight().lock().map_err(|_| "in-flight lock poisoned".to_string())?;
        if !set.insert(episode_id) {
            if force {
                return Err("This episode is already being transcribed.".to_string());
            }
            debug!("Episode {} transcription already in progress; skipping", episode_id);
            return Ok(());
        }
    }
    // Released before a failure is recorded, so a retry started on seeing it isn't skipped.
    let guard = InFlightGuard(episode_id);

    let downloads = audio_processing::episode_downloads(db_pool, episode_id).await?;
    let download = prefer_user
        .and_then(|u| downloads.iter().find(|d| d.user_id == u))
        .or_else(|| downloads.first());
    let (file_path, is_temp, fingerprint, source, auto_created) = match download {
        Some(d) => {
            // If another user already downloaded this episode, link it for `prefer_user` too so
            // playback and ad-match see their own matching server download automatically.
            if let Some(uid) = prefer_user {
                if d.user_id != uid && db_pool.download_status().await.unwrap_or(false) {
                    if let Ok(Some(dl)) = ensure_episode_download(db_pool, episode_id, Some(uid)).await {
                        (dl.path, false, dl.fingerprint, AUDIO_SOURCE_DOWNLOAD, dl.created_for)
                    } else {
                        (
                            d.path.clone(),
                            false,
                            audio_processing::download_fingerprint(db_pool, d, episode_id).await,
                            AUDIO_SOURCE_DOWNLOAD,
                            None,
                        )
                    }
                } else {
                    (
                        d.path.clone(),
                        false,
                        audio_processing::download_fingerprint(db_pool, d, episode_id).await,
                        AUDIO_SOURCE_DOWNLOAD,
                        None,
                    )
                }
            } else {
                (
                    d.path.clone(),
                    false,
                    audio_processing::download_fingerprint(db_pool, d, episode_id).await,
                    AUDIO_SOURCE_DOWNLOAD,
                    None,
                )
            }
        }
        None => {
            if let Some(dl) = ensure_episode_download(db_pool, episode_id, prefer_user).await? {
                (dl.path, false, dl.fingerprint, AUDIO_SOURCE_DOWNLOAD, dl.created_for)
            } else {
                let tmp = fetch_episode_audio_temp(db_pool, episode_id).await?;
                let fp = audio_processing::audio_fingerprint(&tmp).await.ok();
                (tmp, true, fp, AUDIO_SOURCE_STREAM, None)
            }
        }
    };

    let previous = analyzed_audio(db_pool, episode_id).await;
    clear_generated(db_pool, episode_id).await?;
    let transcript_id = insert_running(db_pool, episode_id).await?;

    let result = match ai_settings::asr_route(db_pool).await {
        ai_settings::AiRoute::Sidecar => {
            // Use the admin-configured whisper model (AISettings), falling back to the sidecar default.
            let model = ai_settings::transcription_model(db_pool).await;
            ai_client::transcribe(&file_path, None, Some(&model), on_progress).await
        }
        _ => match ai_settings::remote_asr(db_pool).await {
            Ok(asr) => transcription_openai::transcribe(&file_path, &asr, on_progress).await,
            Err(e) => Err(e),
        },
    };
    match result {
        Ok(result) => {
            if is_temp {
                let _ = std::fs::remove_file(&file_path); // best-effort cleanup
            } else if let Some((ep_id, _)) = auto_created {
                audio_processing::maybe_detect_silence_after_download(db_pool.clone(), ep_id);
            }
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
            debug!("Stored transcript for episode {} ({} segments, {} copy)", episode_id, result.segments.len(), source);

            // Ads found on another copy don't line up with this one: drop them and detect again.
            let same_copy = matches!((&previous, &audio.fingerprint), (Some(p), Some(fp)) if p.fingerprint.as_deref() == Some(fp.as_str()));
            let mut redetect = false;
            if !same_copy {
                redetect = crate::services::ad_detection::clear_ad_segments(db_pool, episode_id).await?;
            }
            // Chain ad detection if a subscriber opted in, or ads had been found before (safe
            // against the ad path's own transcription trigger via an in-flight guard).
            crate::services::ad_detection::maybe_detect_ads_after_transcript(db_pool.clone(), episode_id, redetect);
            Ok(())
        }
        Err(e) => {
            if is_temp {
                let _ = std::fs::remove_file(&file_path); // best-effort cleanup
            } else if let Some((ep_id, uid)) = auto_created {
                cleanup_failed_auto_download(db_pool, ep_id, uid, &file_path).await;
            }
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
    episode_id: i32,
) -> Result<Option<StoredTranscript>, String> {
    let transcript = dialect_match!(db_pool, {
        pg(pool) => q::query(r#"
            SELECT source, language, model, transcripttext, segments::text AS segments_text,
                   CASE WHEN status IN ('running','pending') AND createdat < NOW() - INTERVAL '12 hours'
                        THEN 'failed' ELSE status END AS status
            FROM "EpisodeTranscripts"
            WHERE episodeid = $1 AND source = $2
            ORDER BY createdat DESC LIMIT 1
        "#)
        .bind(episode_id)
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
            WHERE EpisodeID = ? AND Source = ?
            ORDER BY CreatedAt DESC LIMIT 1
        "#)
        .bind(episode_id)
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
    episode_id: i32,
    format: TranscriptFormat,
) -> Result<Option<String>, String> {
    let stored = match get_episode_transcript(db_pool, episode_id).await? {
        Some(t) if t.status == "complete" => t,
        _ => return Ok(None),
    };
    let segments: Vec<serde_json::Value> = match stored.segments.as_deref() {
        Some(json) => serde_json::from_str(json).map_err(|e| e.to_string())?,
        None => Vec::new(),
    };
    let cues = segments.iter().map(|seg| {
        let start = seg.get("start").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let end = seg.get("end").and_then(|v| v.as_f64()).unwrap_or(start);
        let text = seg.get("text").and_then(|v| v.as_str()).unwrap_or("").trim();
        (start, end, text)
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
            None if !segments.is_empty() => cues.map(|(_, _, text)| text).collect::<Vec<_>>().join("\n") + "\n",
            None => return Ok(None),
        },
    }))
}

/// The finished generated transcript for an episode as SRT, for the in-app transcript view.
pub async fn get_episode_transcript_srt(
    db_pool: &DatabasePool,
    episode_id: i32,
) -> Result<Option<String>, String> {
    export_episode_transcript(db_pool, episode_id, TranscriptFormat::Srt).await
}

/// Update a podcast's auto-transcribe opt-in (owner-scoped, like the silence-trim setter).
pub async fn set_auto_transcribe(
    db_pool: &DatabasePool,
    podcast_id: i32,
    user_id: i32,
    enabled: bool,
) -> Result<(), String> {
    dialect_match!(db_pool, {
        pg(pool) => {
            q::query(r#"UPDATE "Podcasts" SET autotranscribe = $1 WHERE podcastid = $2 AND userid = $3"#)
                .bind(enabled)
                .bind(podcast_id)
                .bind(user_id)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
        },
        mysql(pool) => {
            sqlx::query("UPDATE Podcasts SET AutoTranscribe = ? WHERE PodcastID = ? AND UserID = ?")
                .bind(enabled)
                .bind(podcast_id)
                .bind(user_id)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
        },
    });
    Ok(())
}

/// Read a podcast's auto-transcribe setting.
pub async fn get_auto_transcribe(db_pool: &DatabasePool, podcast_id: i32) -> Result<bool, String> {
    let enabled = dialect_match!(db_pool, {
        pg(pool) => q::query(
            r#"SELECT COALESCE(autotranscribe, FALSE) AS a FROM "Podcasts" WHERE podcastid = $1"#,
        )
        .bind(podcast_id)
        .fetch_optional(pool)
        .await
        .map_err(|e| e.to_string())?
        .and_then(|r| r.try_get::<bool, _>("a").ok())
        .unwrap_or(false),
        mysql(pool) => sqlx::query(
            "SELECT COALESCE(AutoTranscribe, 0) AS a FROM Podcasts WHERE PodcastID = ?",
        )
        .bind(podcast_id)
        .fetch_optional(pool)
        .await
        .map_err(|e| e.to_string())?
        .and_then(|r| r.try_get::<i8, _>("a").ok())
        .map(|a| a != 0)
        .unwrap_or(false),
    });
    Ok(enabled)
}

/// Whether any subscription to the episode's feed opted into auto-transcription (or an admin turned
/// it on for every podcast), and whether one of those also auto-downloads to the server.
async fn auto_transcribe_opt_in(db_pool: &DatabasePool, episode_id: i32) -> (bool, bool) {
    let row = dialect_match!(db_pool, {
        pg(pool) => q::query(r#"
            SELECT COALESCE(BOOL_OR(COALESCE(p.autotranscribe, FALSE)), FALSE) AS t,
                   COALESCE(BOOL_OR(COALESCE(p.autotranscribe, FALSE) AND COALESCE(p.autodownload, FALSE)), FALSE) AS d,
                   COALESCE(BOOL_OR(COALESCE(p.autodownload, FALSE)), FALSE) AS a,
                   COUNT(p.podcastid) > 0 AS s
            FROM "Episodes" e JOIN "Podcasts" p ON e.feedid = p.feedid
            WHERE e.episodeid = $1
        "#)
        .bind(episode_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .map(|r| {
            let flag = |c: &str| r.try_get::<bool, _>(c).unwrap_or(false);
            (flag("t"), flag("d"), flag("a"), flag("s"))
        }),
        mysql(pool) => sqlx::query("
            SELECT CAST(COALESCE(MAX(COALESCE(p.AutoTranscribe, 0)), 0) AS SIGNED) AS t,
                   CAST(COALESCE(MAX(COALESCE(p.AutoTranscribe, 0) AND COALESCE(p.AutoDownload, 0)), 0) AS SIGNED) AS d,
                   CAST(COALESCE(MAX(COALESCE(p.AutoDownload, 0)), 0) AS SIGNED) AS a,
                   CAST(COUNT(p.PodcastID) > 0 AS SIGNED) AS s
            FROM Episodes e JOIN Podcasts p ON e.FeedID = p.FeedID
            WHERE e.EpisodeID = ?
        ")
        .bind(episode_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .map(|r| {
            let flag = |c: &str| r.try_get::<i64, _>(c).is_ok_and(|v| v != 0);
            (flag("t"), flag("d"), flag("a"), flag("s"))
        }),
    });
    let Some((opted_in, downloads, any_downloads, subscribed)) = row else { return (false, false) };
    if subscribed && ai_settings::auto_defaults(db_pool).await.auto_transcribe_all {
        (true, any_downloads)
    } else {
        (opted_in, downloads)
    }
}

/// Auto-transcribe hook for a newly arrived episode. When an opted-in subscription also
/// auto-downloads, this waits for the download instead ([`after_download`]), so the transcript
/// and ad times come from the copy that gets played.
pub fn maybe_transcribe_new_episode(db_pool: DatabasePool, episode_id: i32) {
    tokio::spawn(async move {
        if !ai_client::transcription_active(&db_pool).await {
            return;
        }
        let (opted_in, downloads) = auto_transcribe_opt_in(&db_pool, episode_id).await;
        if opted_in && !downloads {
            let job = || transcribe_episode(&db_pool, episode_id, false, None, |_| {});
            if let Err(e) = ai_client::retry_if_interrupted(job).await {
                warn!("Auto-transcription failed for episode {}: {}", episode_id, e);
            }
        }
    });
}

/// Hook run when a user's server download finishes. Transcribes it if the feed opted in and has no
/// transcript yet, and redoes the transcript (and ad times) on this download when the existing one
/// came from a copy that no longer exists on the server, e.g. a one-off stream with other ads.
pub fn after_download(db_pool: DatabasePool, episode_id: i32, user_id: i32) {
    tokio::spawn(async move {
        if !ai_client::transcription_active(&db_pool).await {
            return;
        }
        let (opted_in, _) = auto_transcribe_opt_in(&db_pool, episode_id).await;
        let analyzed = analyzed_audio(&db_pool, episode_id).await;

        let force = match &analyzed {
            None => {
                if !opted_in {
                    return;
                }
                false
            }
            Some(copy) => {
                let downloads = audio_processing::episode_downloads(&db_pool, episode_id).await.unwrap_or_default();
                let mut analyzed_copy_on_server = false;
                for d in &downloads {
                    let fp = audio_processing::download_fingerprint(&db_pool, d, episode_id).await;
                    if fp.is_some() && fp == copy.fingerprint {
                        analyzed_copy_on_server = true;
                        break;
                    }
                }
                if analyzed_copy_on_server {
                    return; // this download is that copy, or another user's download still is
                }
                true
            }
        };
        let job = || transcribe_episode(&db_pool, episode_id, force, Some(user_id), |_| {});
        if let Err(e) = ai_client::retry_if_interrupted(job).await {
            warn!("Transcription after download failed for episode {}: {}", episode_id, e);
        }
    });
}
