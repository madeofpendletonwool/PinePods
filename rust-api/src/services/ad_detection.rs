//! Ad/sponsor detection pipeline (#790): feeds an episode's stored transcript segments to an LLM —
//! a remote one called directly (`ad_detection_llm`), or the optional `pinepods-ai` sidecar's local
//! one — which labels ad spans, and stores those as `EpisodeSkipSegments` rows with
//! `Kind='ad'`/`Source='auto-ad'`.
//!
//! Ad segments are content-level (one detection per episode, shared across subscribers). Because
//! this is a multi-user app, the *review/skip* decision is per-user: `EpisodeAdSkipReview` holds
//! each user's per-segment override, falling back to the podcast's `AdSkipAutoActivate` default.

use crate::database::DatabasePool;
use crate::services::ai_client::AiSegment;
use crate::services::ai_progress::AiProgress;
use crate::services::{ad_detection_llm, ai_client, ai_settings, audio_processing, transcription};
use serde::Serialize;
use sqlx::Row;
use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};
use tracing::{debug, warn};
use crate::database::dialect::dialect_match;

/// Episodes currently being ad-scanned, so two triggers (e.g. the post-transcription chain and a
/// manual request) don't run the LLM twice for the same episode.
fn in_flight() -> &'static Mutex<HashSet<i32>> {
    static S: OnceLock<Mutex<HashSet<i32>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashSet::new()))
}

/// RAII marker removing the episode from the in-flight set on drop.
struct InFlightGuard(i32);
impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if let Ok(mut set) = in_flight().lock() {
            set.remove(&self.0);
        }
    }
}

/// (episode, user) pairs waiting for that user's server download to finish before ads are
/// detected on it.
fn detect_after_download() -> &'static Mutex<HashSet<(i32, i32)>> {
    static S: OnceLock<Mutex<HashSet<(i32, i32)>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Detect ads on the user's server download of the episode once it finishes.
pub fn request_detect_after_download(episode_id: i32, user_id: i32) {
    if let Ok(mut set) = detect_after_download().lock() {
        set.insert((episode_id, user_id));
    }
}

/// Whether a detection was waiting on this download (and stop waiting).
pub fn take_detect_after_download(episode_id: i32, user_id: i32) -> bool {
    detect_after_download()
        .lock()
        .map(|mut set| set.remove(&(episode_id, user_id)))
        .unwrap_or(false)
}

/// Source tag written to `EpisodeSkipSegments.Source` for AI-detected ads.
pub const SOURCE_AD: &str = "auto-ad";
/// `Kind` value for ad ranges.
pub const KIND_AD: &str = "ad";

/// A skip range enriched with its DB id and (for ads) the requesting user's effective status.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct SkipSegmentView {
    pub segment_id: i32,
    pub kind: String,
    pub start_time: f64,
    pub end_time: f64,
    pub source: String,
    /// For `kind='ad'`: `"active"`/`"confirmed"` (skip), `"pending"`/`"rejected"` (don't skip).
    /// `None` for non-ad kinds (e.g. silence).
    pub status: Option<String>,
}

/// Whether ad detection has already run for this episode (its own guard column).
async fn already_detected(db_pool: &DatabasePool, episode_id: i32) -> bool {
    dialect_match!(db_pool, {
        pg(pool) => q::query(
            r#"SELECT COALESCE(adsdetected, FALSE) AS d FROM "Episodes" WHERE episodeid = $1"#,
        )
        .bind(episode_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .and_then(|r| r.try_get::<bool, _>("d").ok())
        .unwrap_or(false),
        mysql(pool) => sqlx::query(
            "SELECT COALESCE(AdsDetected, 0) AS d FROM Episodes WHERE EpisodeID = ?",
        )
        .bind(episode_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .and_then(|r| r.try_get::<i8, _>("d").ok())
        .map(|d| d != 0)
        .unwrap_or(false),
    })
}

/// Replace this episode's ad segments (scoped by Source so silence rows are untouched) and mark
/// it analyzed. Returns the number of ad ranges written.
async fn store_ad_segments(
    db_pool: &DatabasePool,
    episode_id: i32,
    segments: &[(f64, f64)],
) -> Result<usize, String> {
    dialect_match!(db_pool, {
        pg(pool) => {
            q::query(r#"DELETE FROM "EpisodeSkipSegments" WHERE episodeid = $1 AND source = $2"#)
                .bind(episode_id)
                .bind(SOURCE_AD)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
            for (start, end) in segments {
                q::query(r#"
                    INSERT INTO "EpisodeSkipSegments" (episodeid, kind, starttime, endtime, source)
                    VALUES ($1, $2, $3, $4, $5)
                "#)
                .bind(episode_id)
                .bind(KIND_AD)
                .bind(*start)
                .bind(*end)
                .bind(SOURCE_AD)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
            }
            q::query(r#"UPDATE "Episodes" SET adsdetected = TRUE WHERE episodeid = $1"#)
                .bind(episode_id)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
        },
        mysql(pool) => {
            sqlx::query("DELETE FROM EpisodeSkipSegments WHERE EpisodeID = ? AND Source = ?")
                .bind(episode_id)
                .bind(SOURCE_AD)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
            for (start, end) in segments {
                sqlx::query("
                    INSERT INTO EpisodeSkipSegments (EpisodeID, Kind, StartTime, EndTime, Source)
                    VALUES (?, ?, ?, ?, ?)
                ")
                .bind(episode_id)
                .bind(KIND_AD)
                .bind(*start)
                .bind(*end)
                .bind(SOURCE_AD)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
            }
            sqlx::query("UPDATE Episodes SET AdsDetected = TRUE WHERE EpisodeID = ?")
                .bind(episode_id)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
        },
    });
    Ok(segments.len())
}

/// Whether ad detection has run for the episode.
pub async fn has_ad_segments(db_pool: &DatabasePool, episode_id: i32) -> bool {
    already_detected(db_pool, episode_id).await
}

/// Drop the episode's detected ads and mark it not yet scanned. Returns whether it had been
/// scanned, so the caller can scan again.
pub async fn clear_ad_segments(db_pool: &DatabasePool, episode_id: i32) -> Result<bool, String> {
    let was_detected = already_detected(db_pool, episode_id).await;
    if !was_detected {
        return Ok(false);
    }
    dialect_match!(db_pool, {
        pg(pool) => {
            q::query(r#"DELETE FROM "EpisodeSkipSegments" WHERE episodeid = $1 AND source = $2"#)
                .bind(episode_id)
                .bind(SOURCE_AD)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
            q::query(r#"UPDATE "Episodes" SET adsdetected = FALSE WHERE episodeid = $1"#)
                .bind(episode_id)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
        },
        mysql(pool) => {
            sqlx::query("DELETE FROM EpisodeSkipSegments WHERE EpisodeID = ? AND Source = ?")
                .bind(episode_id)
                .bind(SOURCE_AD)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
            sqlx::query("UPDATE Episodes SET AdsDetected = FALSE WHERE EpisodeID = ?")
                .bind(episode_id)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
        },
    });
    Ok(true)
}

/// Fetch the episode's stored generated transcript segments, transcribing first if none exist.
/// When `user_id` has a server download that isn't the copy the transcript came from, the
/// transcript is redone on that download, since that is what the user will play.
async fn ensure_transcript_segments(
    db_pool: &DatabasePool,
    episode_id: i32,
    user_id: Option<i32>,
    progress: &AiProgress,
) -> Result<Vec<AiSegment>, String> {
    let mut retranscribe = false;
    if let (Some(uid), Some(copy)) = (user_id, transcription::analyzed_audio(db_pool, episode_id).await) {
        let downloads = audio_processing::episode_downloads(db_pool, episode_id).await?;
        if let Some(d) = downloads.iter().find(|d| d.user_id == uid) {
            let fp = audio_processing::download_fingerprint(db_pool, d, episode_id).await;
            if fp.is_some() && fp != copy.fingerprint {
                debug!("Ad detection: episode {} transcript is from another copy; redoing it on user {}'s download", episode_id, uid);
                retranscribe = true;
            }
        }
    }

    if !retranscribe {
        if let Some(t) = transcription::get_episode_transcript(db_pool, episode_id).await? {
            if t.status == "complete" {
                if let Some(seg_json) = t.segments {
                    let segs: Vec<AiSegment> =
                        serde_json::from_str(&seg_json).map_err(|e| format!("bad transcript segments: {}", e))?;
                    if !segs.is_empty() {
                        return Ok(segs);
                    }
                }
            }
        }
        debug!("Ad detection: episode {} has no transcript; transcribing first", episode_id);
    }
    progress.step("Step 1 of 2: ");
    transcription::transcribe_episode(db_pool, episode_id, retranscribe, user_id, progress).await?;
    progress.step("Step 2 of 2: ");
    let t = transcription::get_episode_transcript(db_pool, episode_id)
        .await?
        .ok_or_else(|| "transcript unavailable after transcription".to_string())?;
    if t.status != "complete" {
        return Err("the episode is still being transcribed; try again when it finishes".to_string());
    }
    let seg_json = t.segments.ok_or_else(|| "transcript has no segments".to_string())?;
    serde_json::from_str(&seg_json).map_err(|e| format!("bad transcript segments: {}", e))
}

/// Ad spans covering more than this share of an episode are a misread, not an ad break.
const MAX_AD_SHARE: f64 = 0.5;

/// Detect ads for an episode: ensure a transcript exists, run the LLM, store the ad ranges.
/// Returns how many ads were found, or `None` if it was already scanned or is being scanned.
/// `user_id` is who asked (see [`ensure_transcript_segments`]); `None` for automatic runs.
pub async fn detect_episode_ads(
    db_pool: &DatabasePool,
    episode_id: i32,
    force: bool,
    user_id: Option<i32>,
    progress: &AiProgress,
) -> Result<Option<usize>, String> {
    if !ai_client::ad_detection_active(db_pool).await {
        return Err("AI features are off or ad detection is not configured".to_string());
    }
    if !force && already_detected(db_pool, episode_id).await {
        debug!("Episode {} already ad-scanned; skipping", episode_id);
        return Ok(None);
    }

    // Skip if another detection for this episode is already running.
    {
        let mut set = in_flight().lock().map_err(|_| "in-flight lock poisoned".to_string())?;
        if set.contains(&episode_id) {
            debug!("Episode {} ad detection already in progress; skipping", episode_id);
            return Ok(None);
        }
        set.insert(episode_id);
    }
    let _guard = InFlightGuard(episode_id);

    let segments = ensure_transcript_segments(db_pool, episode_id, user_id, progress).await?;
    let length = segments.last().map(|s| s.end).unwrap_or(0.0);
    let llm = ai_settings::resolve_llm_spec(db_pool).await?;
    let result = if ai_settings::is_remote_llm(&llm.backend) {
        progress.stage("Detecting ads");
        ad_detection_llm::detect_ads(&segments, &llm, |p| progress.fraction(p)).await?
    } else {
        ai_client::detect_ads(&segments, None, &llm, progress).await?
    };
    let spans: Vec<(f64, f64)> = result
        .segments
        .iter()
        .map(|s| (s.start.max(0.0), s.end))
        .filter(|(start, end)| {
            let keep = end > start && (length <= 0.0 || end - start <= length * MAX_AD_SHARE);
            if !keep {
                warn!("Ad detection: ignoring implausible span {:.0}-{:.0}s in episode {}", start, end, episode_id);
            }
            keep
        })
        .collect();
    let n = store_ad_segments(db_pool, episode_id, &spans).await?;
    debug!("Ad detection stored {} ad span(s) for episode {}", n, episode_id);
    Ok(Some(n))
}

/// Chain hook run at the tail of a successful transcription: if any subscriber to the episode's
/// feed opted into auto ad-detection, an admin turned it on for every podcast, or `redetect` (the
/// episode had ads found on an earlier transcript), detect ads once (content-level). Detached;
/// never blocks.
pub fn maybe_detect_ads_after_transcript(db_pool: DatabasePool, episode_id: i32, redetect: bool) {
    tokio::spawn(async move {
        if !ai_client::ad_detection_active(&db_pool).await {
            return;
        }
        let any_opted_in = dialect_match!(db_pool, {
            pg(ref pool) => q::query(r#"
                SELECT EXISTS(
                    SELECT 1 FROM "Episodes" e JOIN "Podcasts" p ON e.feedid = p.feedid
                    WHERE e.episodeid = $1 AND COALESCE(p.autoaddetect, FALSE) = TRUE
                ) AS any_on
            "#)
            .bind(episode_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten()
            .and_then(|r| r.try_get::<bool, _>("any_on").ok())
            .unwrap_or(false),
            mysql(ref pool) => sqlx::query("
                SELECT EXISTS(
                    SELECT 1 FROM Episodes e JOIN Podcasts p ON e.FeedID = p.FeedID
                    WHERE e.EpisodeID = ? AND COALESCE(p.AutoAdDetect, 0) = 1
                ) AS any_on
            ")
            .bind(episode_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten()
            .and_then(|r| r.try_get::<i64, _>("any_on").ok())
            .map(|v| v != 0)
            .unwrap_or(false),
        });

        let everywhere = ai_settings::auto_defaults(&db_pool).await.auto_detect_ads_all;
        if any_opted_in || everywhere || redetect {
            let progress = AiProgress::default();
            let job = || detect_episode_ads(&db_pool, episode_id, false, None, &progress);
            if let Err(e) = ai_client::retry_if_interrupted(job).await {
                warn!("Auto ad-detection failed for episode {}: {}", episode_id, e);
            }
        }
    });
}

/// Update a podcast's auto-ad-detect opt-in (owner-scoped).
pub async fn set_auto_ad_detect(
    db_pool: &DatabasePool,
    podcast_id: i32,
    user_id: i32,
    enabled: bool,
) -> Result<(), String> {
    dialect_match!(db_pool, {
        pg(pool) => {
            q::query(r#"UPDATE "Podcasts" SET autoaddetect = $1 WHERE podcastid = $2 AND userid = $3"#)
                .bind(enabled).bind(podcast_id).bind(user_id)
                .execute(pool).await.map_err(|e| e.to_string())?;
        },
        mysql(pool) => {
            sqlx::query("UPDATE Podcasts SET AutoAdDetect = ? WHERE PodcastID = ? AND UserID = ?")
                .bind(enabled).bind(podcast_id).bind(user_id)
                .execute(pool).await.map_err(|e| e.to_string())?;
        },
    });
    Ok(())
}

/// Read a podcast's auto-ad-detect setting.
pub async fn get_auto_ad_detect(db_pool: &DatabasePool, podcast_id: i32) -> Result<bool, String> {
    let enabled = dialect_match!(db_pool, {
        pg(pool) => q::query(
            r#"SELECT COALESCE(autoaddetect, FALSE) AS a FROM "Podcasts" WHERE podcastid = $1"#,
        )
        .bind(podcast_id).fetch_optional(pool).await.map_err(|e| e.to_string())?
        .and_then(|r| r.try_get::<bool, _>("a").ok()).unwrap_or(false),
        mysql(pool) => sqlx::query(
            "SELECT COALESCE(AutoAdDetect, 0) AS a FROM Podcasts WHERE PodcastID = ?",
        )
        .bind(podcast_id).fetch_optional(pool).await.map_err(|e| e.to_string())?
        .and_then(|r| r.try_get::<i8, _>("a").ok()).map(|a| a != 0).unwrap_or(false),
    });
    Ok(enabled)
}

/// Update a podcast's ad-skip auto-activate setting (owner-scoped).
pub async fn set_ad_skip_auto_activate(
    db_pool: &DatabasePool,
    podcast_id: i32,
    user_id: i32,
    enabled: bool,
) -> Result<(), String> {
    dialect_match!(db_pool, {
        pg(pool) => {
            q::query(r#"UPDATE "Podcasts" SET adskipautoactivate = $1 WHERE podcastid = $2 AND userid = $3"#)
                .bind(enabled).bind(podcast_id).bind(user_id)
                .execute(pool).await.map_err(|e| e.to_string())?;
        },
        mysql(pool) => {
            sqlx::query("UPDATE Podcasts SET AdSkipAutoActivate = ? WHERE PodcastID = ? AND UserID = ?")
                .bind(enabled).bind(podcast_id).bind(user_id)
                .execute(pool).await.map_err(|e| e.to_string())?;
        },
    });
    Ok(())
}

/// Read a podcast's ad-skip auto-activate setting (default TRUE).
pub async fn get_ad_skip_auto_activate(db_pool: &DatabasePool, podcast_id: i32) -> Result<bool, String> {
    let enabled = dialect_match!(db_pool, {
        pg(pool) => q::query(
            r#"SELECT COALESCE(adskipautoactivate, TRUE) AS a FROM "Podcasts" WHERE podcastid = $1"#,
        )
        .bind(podcast_id).fetch_optional(pool).await.map_err(|e| e.to_string())?
        .and_then(|r| r.try_get::<bool, _>("a").ok()).unwrap_or(true),
        mysql(pool) => sqlx::query(
            "SELECT COALESCE(AdSkipAutoActivate, 1) AS a FROM Podcasts WHERE PodcastID = ?",
        )
        .bind(podcast_id).fetch_optional(pool).await.map_err(|e| e.to_string())?
        .and_then(|r| r.try_get::<i8, _>("a").ok()).map(|a| a != 0).unwrap_or(true),
    });
    Ok(enabled)
}

/// Record a user's confirm/deny of an ad segment. `status` must be `confirmed` or `rejected`.
pub async fn set_ad_segment_review(
    db_pool: &DatabasePool,
    user_id: i32,
    segment_id: i32,
    status: &str,
) -> Result<(), String> {
    if status != "confirmed" && status != "rejected" {
        return Err("status must be 'confirmed' or 'rejected'".to_string());
    }
    dialect_match!(db_pool, {
        pg(pool) => {
            q::query(r#"
                INSERT INTO "EpisodeAdSkipReview" (userid, segmentid, status)
                VALUES ($1, $2, $3)
                ON CONFLICT (userid, segmentid) DO UPDATE SET status = EXCLUDED.status, createdat = CURRENT_TIMESTAMP
            "#)
            .bind(user_id).bind(segment_id).bind(status)
            .execute(pool).await.map_err(|e| e.to_string())?;
        },
        mysql(pool) => {
            sqlx::query("
                INSERT INTO EpisodeAdSkipReview (UserID, SegmentID, Status)
                VALUES (?, ?, ?)
                ON DUPLICATE KEY UPDATE Status = VALUES(Status), CreatedAt = CURRENT_TIMESTAMP
            ")
            .bind(user_id).bind(segment_id).bind(status)
            .execute(pool).await.map_err(|e| e.to_string())?;
        },
    });
    Ok(())
}

/// Read an episode's skip segments for a specific user, resolving each ad segment's effective
/// status (per-user override, else the podcast's auto-activate default). Silence segments carry
/// `status = None`. Replaces the plain `audio_processing::get_episode_skip_segments` on the
/// client-facing read path so the player and the transcript review UI share one shape.
pub async fn get_episode_skip_segments_for_user(
    db_pool: &DatabasePool,
    user_id: i32,
    episode_id: i32,
) -> Result<Vec<SkipSegmentView>, String> {
    let rows: Vec<(i32, String, f64, f64, String, Option<String>, bool)> = dialect_match!(db_pool, {
        pg(pool) => q::query(r#"
            SELECT s.segmentid, s.kind, s.starttime, s.endtime, s.source,
                   r.status AS review_status,
                   COALESCE(p.adskipautoactivate, TRUE) AS auto_activate
            FROM "EpisodeSkipSegments" s
            LEFT JOIN "EpisodeAdSkipReview" r ON r.segmentid = s.segmentid AND r.userid = $2
            LEFT JOIN "Episodes" e ON e.episodeid = s.episodeid
            LEFT JOIN "Podcasts" p ON p.feedid = e.feedid AND p.userid = $2
            WHERE s.episodeid = $1
            ORDER BY s.starttime
        "#)
        .bind(episode_id).bind(user_id)
        .fetch_all(pool).await.map_err(|e| e.to_string())?
        .into_iter()
        .map(|r| (
            r.try_get::<i32, _>("segmentid").unwrap_or(0),
            r.try_get::<String, _>("kind").unwrap_or_default(),
            r.try_get::<f64, _>("starttime").unwrap_or(0.0),
            r.try_get::<f64, _>("endtime").unwrap_or(0.0),
            r.try_get::<String, _>("source").unwrap_or_default(),
            r.try_get::<Option<String>, _>("review_status").ok().flatten(),
            r.try_get::<bool, _>("auto_activate").unwrap_or(true),
        ))
        .collect(),
        mysql(pool) => sqlx::query(r#"
            SELECT s.SegmentID AS segmentid, s.Kind AS kind, s.StartTime AS starttime,
                   s.EndTime AS endtime, s.Source AS source,
                   r.Status AS review_status,
                   COALESCE(p.AdSkipAutoActivate, 1) AS auto_activate
            FROM EpisodeSkipSegments s
            LEFT JOIN EpisodeAdSkipReview r ON r.SegmentID = s.SegmentID AND r.UserID = ?
            LEFT JOIN Episodes e ON e.EpisodeID = s.EpisodeID
            LEFT JOIN Podcasts p ON p.FeedID = e.FeedID AND p.UserID = ?
            WHERE s.EpisodeID = ?
            ORDER BY s.StartTime
        "#)
        .bind(user_id).bind(user_id).bind(episode_id)
        .fetch_all(pool).await.map_err(|e| e.to_string())?
        .into_iter()
        .map(|r| (
            r.try_get::<i32, _>("segmentid").unwrap_or(0),
            r.try_get::<String, _>("kind").unwrap_or_default(),
            r.try_get::<f64, _>("starttime").unwrap_or(0.0),
            r.try_get::<f64, _>("endtime").unwrap_or(0.0),
            r.try_get::<String, _>("source").unwrap_or_default(),
            r.try_get::<Option<String>, _>("review_status").ok().flatten(),
            r.try_get::<i8, _>("auto_activate").map(|v| v != 0).unwrap_or(true),
        ))
        .collect(),
    });

    Ok(rows
        .into_iter()
        .map(|(segment_id, kind, start_time, end_time, source, review_status, auto_activate)| {
            let status = if kind == KIND_AD {
                Some(match review_status {
                    Some(s) => s, // 'confirmed' | 'rejected'
                    None => if auto_activate { "active".to_string() } else { "pending".to_string() },
                })
            } else {
                None
            };
            SkipSegmentView { segment_id, kind, start_time, end_time, source, status }
        })
        .collect())
}

/// How a user's playback copy relates to the copy ads were detected on.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct AdAudioMatch {
    /// The copy the ad times were found on; `None` before any transcript exists.
    pub analyzed: Option<transcription::AudioCopy>,
    /// `match`: the user's server download is that copy, so ad times are exact. `mismatch`: the
    /// user's download is a different copy. `unknown`: the transcript predates recording copies.
    /// `none`: no server download (the user streams, and dynamically inserted ads may sit
    /// elsewhere).
    pub download: String,
}

pub async fn ad_audio_match(db_pool: &DatabasePool, user_id: i32, episode_id: i32) -> AdAudioMatch {
    let analyzed = transcription::analyzed_audio(db_pool, episode_id).await;
    let downloads = audio_processing::episode_downloads(db_pool, episode_id).await.unwrap_or_default();
    let download = match downloads.iter().find(|d| d.user_id == user_id) {
        None => "none",
        Some(d) => {
            let fp = audio_processing::download_fingerprint(db_pool, d, episode_id).await;
            match analyzed.as_ref().and_then(|a| a.fingerprint.as_ref()) {
                Some(analyzed_fp) if fp.as_ref() == Some(analyzed_fp) => "match",
                Some(_) => "mismatch",
                // Transcripts made before copies were recorded.
                None => "unknown",
            }
        }
    };
    AdAudioMatch { analyzed, download: download.to_string() }
}
