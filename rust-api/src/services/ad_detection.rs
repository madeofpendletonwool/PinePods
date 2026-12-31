//! Ad/sponsor detection pipeline (#790): feeds an episode's stored transcript segments to an LLM —
//! a remote one called directly (`ad_detection_llm`), or the optional `pinepods-ai` sidecar's local
//! one — which labels ad spans, and stores those as `EpisodeSkipSegments` rows with
//! `Kind='ad'`/`Source='auto-ad'`.
//!
//! Ad segments are content-level (one detection per episode, shared across subscribers). Because
//! this is a multi-user app, the *review/skip* decision is per-user: `EpisodeAdSkipReview` holds
//! each user's per-segment override, falling back to the podcast's `AdSkipAutoActivate` default.

use crate::database::DatabasePool;
use crate::services::ai_client::{AiSegment, JobProgress};
use crate::services::media::MediaRef;
use crate::services::auto_processing::{self, When};
use crate::services::shared_videos::{self, Work};
use crate::services::{ad_detection_llm, ai_client, ai_settings, audio_processing, transcription};
use serde::Serialize;
use sqlx::Row;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use tracing::{debug, warn};
use crate::database::dialect::dialect_match;

/// Episodes currently being ad-scanned, so two triggers (e.g. the post-transcription chain and a
/// manual request) don't run the LLM twice for the same episode.
fn in_flight() -> &'static Mutex<HashSet<MediaRef>> {
    static S: OnceLock<Mutex<HashSet<MediaRef>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashSet::new()))
}

/// RAII marker removing the episode from the in-flight set on drop.
struct InFlightGuard(MediaRef);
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
    /// SponsorBlock's category, for segments from there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
}

impl SkipSegmentView {
    /// Whether the player skips this range: an ad only while active or confirmed, others always.
    pub fn skips(&self) -> bool {
        self.kind != KIND_AD || self.status.as_deref().is_some_and(ad_skips)
    }
}

/// An ad's status for a user: their review, or what the podcast's settings say without one.
fn ad_status(review: Option<String>, auto_activate: bool) -> String {
    review.unwrap_or_else(|| if auto_activate { "active" } else { "pending" }.to_string())
}

/// Whether an ad with this status is skipped.
fn ad_skips(status: &str) -> bool {
    matches!(status, "active" | "confirmed")
}

/// Whether ad detection has already run for this episode or video (its own guard column).
async fn already_detected(db_pool: &DatabasePool, media: MediaRef) -> bool {
    let ((pg_table, pg_id), (my_table, my_id)) = (media.pg_table(), media.mysql_table());
    let pg_sql = format!("SELECT COALESCE(adsdetected, FALSE) AS d FROM {} WHERE {} = $1", pg_table, pg_id);
    let my_sql = format!("SELECT COALESCE(AdsDetected, 0) AS d FROM {} WHERE {} = ?", my_table, my_id);
    dialect_match!(db_pool, {
        pg(pool) => q::query(sqlx::AssertSqlSafe(pg_sql.as_str()))
            .bind(media.id())
            .fetch_optional(pool)
            .await
            .ok()
            .flatten()
            .and_then(|r| r.try_get::<bool, _>("d").ok())
            .unwrap_or(false),
        mysql(pool) => sqlx::query(sqlx::AssertSqlSafe(my_sql.as_str()))
            .bind(media.id())
            .fetch_optional(pool)
            .await
            .ok()
            .flatten()
            .and_then(|r| r.try_get::<i8, _>("d").ok())
            .map(|d| d != 0)
            .unwrap_or(false),
    })
}

/// Replace the media's ad segments (scoped by Source so silence rows are untouched) and set its
/// `AdsDetected` flag. Returns the number of ad ranges written.
async fn store_ad_segments(
    db_pool: &DatabasePool,
    media: MediaRef,
    segments: &[(f64, f64)],
    detected: bool,
) -> Result<usize, String> {
    let ((pg_table, pg_id), (my_table, my_id)) = (media.pg_table(), media.mysql_table());
    let pg_flag = format!("UPDATE {} SET adsdetected = $1 WHERE {} = $2", pg_table, pg_id);
    let my_flag = format!("UPDATE {} SET AdsDetected = ? WHERE {} = ?", my_table, my_id);
    dialect_match!(db_pool, {
        pg(pool) => {
            q::query(r#"DELETE FROM "EpisodeSkipSegments" WHERE (episodeid = $1 OR videoid = $2) AND source = $3"#)
                .bind(media.episode_id())
                .bind(media.video_id())
                .bind(SOURCE_AD)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
            for (start, end) in segments {
                q::query(r#"
                    INSERT INTO "EpisodeSkipSegments" (episodeid, videoid, kind, starttime, endtime, source)
                    VALUES ($1, $2, $3, $4, $5, $6)
                "#)
                .bind(media.episode_id())
                .bind(media.video_id())
                .bind(KIND_AD)
                .bind(*start)
                .bind(*end)
                .bind(SOURCE_AD)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
            }
            q::query(sqlx::AssertSqlSafe(pg_flag.as_str()))
                .bind(detected)
                .bind(media.id())
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
        },
        mysql(pool) => {
            sqlx::query("DELETE FROM EpisodeSkipSegments WHERE (EpisodeID = ? OR VideoID = ?) AND Source = ?")
                .bind(media.episode_id())
                .bind(media.video_id())
                .bind(SOURCE_AD)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
            for (start, end) in segments {
                sqlx::query("
                    INSERT INTO EpisodeSkipSegments (EpisodeID, VideoID, Kind, StartTime, EndTime, Source)
                    VALUES (?, ?, ?, ?, ?, ?)
                ")
                .bind(media.episode_id())
                .bind(media.video_id())
                .bind(KIND_AD)
                .bind(*start)
                .bind(*end)
                .bind(SOURCE_AD)
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
            }
            sqlx::query(sqlx::AssertSqlSafe(my_flag.as_str()))
                .bind(detected)
                .bind(media.id())
                .execute(pool)
                .await
                .map_err(|e| e.to_string())?;
        },
    });
    Ok(segments.len())
}

/// Whether ad detection has run for the episode or video.
pub async fn has_ad_segments(db_pool: &DatabasePool, media: MediaRef) -> bool {
    already_detected(db_pool, media).await
}

/// Drop the media's detected ads and mark it not yet scanned. Returns whether it had been
/// scanned, so the caller can scan again.
pub async fn clear_ad_segments(db_pool: &DatabasePool, media: MediaRef) -> Result<bool, String> {
    if !already_detected(db_pool, media).await {
        return Ok(false);
    }
    store_ad_segments(db_pool, media, &[], false).await?;
    Ok(true)
}

/// Fetch the media's stored generated transcript segments, transcribing first if none exist.
/// When `user_id` has a server download that isn't the copy the transcript came from, the
/// transcript is redone on that download, since that is what the user will play.
/// `on_transcribe` follows that transcription; it isn't called when one exists.
async fn ensure_transcript_segments(
    db_pool: &DatabasePool,
    media: MediaRef,
    user_id: Option<i32>,
    mut on_transcribe: impl FnMut(JobProgress),
) -> Result<Vec<AiSegment>, String> {
    let mut retranscribe = false;
    if let (Some(uid), MediaRef::Episode(id), Some(copy)) =
        (user_id, media, transcription::analyzed_audio(db_pool, media).await)
    {
        let downloads = audio_processing::episode_downloads(db_pool, id).await?;
        if let Some(d) = downloads.iter().find(|d| d.user_id == uid) {
            let fp = audio_processing::download_fingerprint(db_pool, d, id).await;
            if fp.is_some() && fp != copy.fingerprint {
                debug!(
                    "Ad detection: {} transcript is from another copy; redoing it on user {}'s download",
                    media, uid
                );
                retranscribe = true;
            }
        }
    }

    if !retranscribe {
        if let Some(t) = transcription::get_episode_transcript(db_pool, media).await? {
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
        debug!("Ad detection: {} has no transcript; transcribing first", media);
    }
    // The audio may have to be fetched first, which reports nothing.
    on_transcribe(JobProgress { fraction: 0.0, waiting: false });
    transcription::transcribe_episode(db_pool, media, retranscribe, user_id, on_transcribe).await?;
    let t = transcription::get_episode_transcript(db_pool, media)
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

/// The step a detection is in, for its progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdStage {
    /// The media has no transcript yet, so one is made first.
    Transcribing,
    /// Looking for ads in the transcript.
    Detecting,
}

/// Detect ads for an episode or video: ensure a transcript exists, run the LLM, store the ad
/// ranges. `user_id` is who asked (see [`ensure_transcript_segments`]); `None` for automatic runs.
/// `on_progress` is called with the step and its progress: [`AdStage::Transcribing`] while a
/// missing transcript is made, then [`AdStage::Detecting`] as detection windows complete.
pub async fn detect_episode_ads(
    db_pool: &DatabasePool,
    media: MediaRef,
    force: bool,
    user_id: Option<i32>,
    mut on_progress: impl FnMut(AdStage, JobProgress),
) -> Result<usize, String> {
    if !ai_client::ad_detection_active(db_pool).await {
        return Err("AI features are off or ad detection is not configured".to_string());
    }
    if !force && already_detected(db_pool, media).await {
        debug!("{} already ad-scanned; skipping", media);
        return Ok(0);
    }

    // Skip if another detection for this media is already running.
    {
        let mut set = in_flight().lock().map_err(|_| "in-flight lock poisoned".to_string())?;
        if !set.insert(media) {
            debug!("{} ad detection already in progress; skipping", media);
            return Ok(0);
        }
    }
    let _guard = InFlightGuard(media);

    let segments =
        ensure_transcript_segments(db_pool, media, user_id, |p| on_progress(AdStage::Transcribing, p)).await?;
    let _turn = match media {
        MediaRef::Video(id) => shared_videos::turn(db_pool, id, Work::Ads).await.map_err(|e| e.to_string())?,
        MediaRef::Episode(_) => None,
    };
    if let (MediaRef::Video(id), false) = (media, force) {
        if let Some(ads) = shared_videos::found_ads(db_pool, id).await.map_err(|e| e.to_string())? {
            return store_ad_segments(db_pool, media, &ads, true).await;
        }
    }
    let length = segments.last().map(|s| s.end).unwrap_or(0.0);
    let llm = ai_settings::resolve_llm_spec(db_pool).await?;
    on_progress(AdStage::Detecting, JobProgress { fraction: 0.0, waiting: false });
    let result = if ai_settings::is_remote_llm(&llm.backend) {
        ad_detection_llm::detect_ads(&segments, &llm, |fraction| {
            on_progress(AdStage::Detecting, JobProgress { fraction, waiting: false })
        })
        .await?
    } else {
        ai_client::detect_ads(&segments, None, &llm, |p| on_progress(AdStage::Detecting, p)).await?
    };
    let spans: Vec<(f64, f64)> = result
        .segments
        .iter()
        .map(|s| (s.start.max(0.0), s.end))
        .filter(|(start, end)| {
            let keep = end > start && (length <= 0.0 || end - start <= length * MAX_AD_SHARE);
            if !keep {
                warn!("Ad detection: ignoring implausible span {:.0}-{:.0}s in {}", start, end, media);
            }
            keep
        })
        .collect();
    let n = store_ad_segments(db_pool, media, &spans, true).await?;
    debug!("Ad detection stored {} ad span(s) for {}", n, media);
    Ok(n)
}

/// Chain hook run at the tail of a successful transcription: if a podcast's or the server-wide
/// setting asks for ads in this episode or video, or `redetect` (it had ads found on an earlier
/// transcript), detect ads once (content-level). Detached; never blocks.
pub fn maybe_detect_ads_after_transcript(db_pool: DatabasePool, media: MediaRef, redetect: bool) {
    tokio::spawn(async move {
        if !ai_client::ad_detection_active(&db_pool).await {
            return;
        }
        let wanted = redetect
            || auto_processing::wanted(&db_pool, media, When::Now).await.map(|w| w.detect_ads).unwrap_or(false);
        if wanted {
            let job = || detect_episode_ads(&db_pool, media, false, None, |_, _| {});
            if let Err(e) = ai_client::retry_if_interrupted(job).await {
                warn!("Auto ad-detection failed for {}: {}", media, e);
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

/// The episode or video a detected ad belongs to. SponsorBlock's segments follow the user's
/// categories instead of being reviewed one by one.
pub async fn segment_media(db_pool: &DatabasePool, segment_id: i32) -> Result<Option<MediaRef>, String> {
    let ids: Option<(Option<i32>, Option<i32>)> = dialect_match!(db_pool, {
        pg(pool) => q::query(r#"SELECT episodeid, videoid FROM "EpisodeSkipSegments" WHERE segmentid = $1 AND source <> 'sponsorblock'"#)
            .bind(segment_id)
            .fetch_optional(pool)
            .await
            .map_err(|e| e.to_string())?
            .map(|r| (r.try_get("episodeid").ok().flatten(), r.try_get("videoid").ok().flatten())),
        mysql(pool) => sqlx::query("SELECT EpisodeID, VideoID FROM EpisodeSkipSegments WHERE SegmentID = ? AND Source <> 'sponsorblock'")
            .bind(segment_id)
            .fetch_optional(pool)
            .await
            .map_err(|e| e.to_string())?
            .map(|r| (r.try_get("EpisodeID").ok().flatten(), r.try_get("VideoID").ok().flatten())),
    });
    Ok(match ids {
        Some((Some(id), _)) => Some(MediaRef::Episode(id)),
        Some((None, Some(id))) => Some(MediaRef::Video(id)),
        _ => None,
    })
}

/// Read an episode's or video's skip segments for a specific user (a video's SponsorBlock ones are
/// added by `sponsorblock::video_segments`), resolving each ad segment's effective status (per-user override, else the podcast's auto-activate default). Silence segments carry
/// `status = None`. Replaces the plain `audio_processing::get_episode_skip_segments` on the
/// client-facing read path so the player and the transcript review UI share one shape.
pub async fn get_episode_skip_segments_for_user(
    db_pool: &DatabasePool,
    user_id: i32,
    media: MediaRef,
) -> Result<Vec<SkipSegmentView>, String> {
    let rows: Vec<(i32, String, f64, f64, String, Option<String>, bool)> = dialect_match!(db_pool, {
        pg(pool) => q::query(r#"
            SELECT s.segmentid, s.kind, s.starttime, s.endtime, s.source,
                   r.status AS review_status,
                   COALESCE(p.adskipautoactivate, TRUE) AS auto_activate
            FROM "EpisodeSkipSegments" s
            LEFT JOIN "EpisodeAdSkipReview" r ON r.segmentid = s.segmentid AND r.userid = $2
            LEFT JOIN "Episodes" e ON e.episodeid = s.episodeid
            LEFT JOIN "YouTubeVideos" v ON v.videoid = s.videoid
            LEFT JOIN "Podcasts" p ON (p.feedid = e.feedid OR p.podcastid = v.podcastid) AND p.userid = $2
            WHERE (s.episodeid = $1 OR s.videoid = $3) AND s.source <> 'sponsorblock'
            ORDER BY s.starttime
        "#)
        .bind(media.episode_id()).bind(user_id).bind(media.video_id())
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
            LEFT JOIN YouTubeVideos v ON v.VideoID = s.VideoID
            LEFT JOIN Podcasts p ON (p.FeedID = e.FeedID OR p.PodcastID = v.PodcastID) AND p.UserID = ?
            WHERE (s.EpisodeID = ? OR s.VideoID = ?) AND s.Source <> 'sponsorblock'
            ORDER BY s.StartTime
        "#)
        .bind(user_id).bind(user_id).bind(media.episode_id()).bind(media.video_id())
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
            let status = (kind == KIND_AD).then(|| ad_status(review_status, auto_activate));
            SkipSegmentView { segment_id, kind, start_time, end_time, source, status, category: None }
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
    let analyzed = transcription::analyzed_audio(db_pool, MediaRef::Episode(episode_id)).await;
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

/// What ad detection found for an episode, as one user's player skips it.
#[derive(Debug, Clone, Default, Serialize, utoipa::ToSchema)]
pub struct AdSummary {
    /// Whether ad detection has run for the episode.
    pub detected: bool,
    /// Ad ranges detection found, skipped or not.
    pub found: i32,
    /// Ad ranges the user's player skips (active or confirmed for them).
    pub count: i32,
    /// Seconds those skipped ranges cover.
    pub seconds: f64,
    /// Ad ranges waiting for the user to confirm or deny them.
    pub pending: i32,
    /// Length of the audio copy the ads were found on, when the transcript recorded it.
    pub audio_duration: Option<f64>,
}

/// Whether ads were looked for in each episode, and the length of the audio they were found in.
pub(crate) const DETECTED_SQL: &str = r#"
    SELECT e.episodeid AS episodeid,
           COALESCE(e.adsdetected, FALSE) AS detected,
           (SELECT t.audioduration FROM "EpisodeTranscripts" t
             WHERE t.episodeid = e.episodeid AND t.status = 'complete'
               AND t.audioduration IS NOT NULL
             ORDER BY t.transcriptid DESC LIMIT 1) AS audioduration
    FROM "Episodes" e
    WHERE e.episodeid = ANY($1)
"#;

/// Ad-detection summaries for `user_id`, keyed by episode id. Ids with no episode row are absent.
pub async fn episode_ad_summaries(
    db_pool: &DatabasePool,
    user_id: i32,
    episode_ids: &[i32],
) -> Result<HashMap<i32, AdSummary>, String> {
    if episode_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i32, bool, Option<f64>)> = dialect_match!(db_pool, {
        pg(pool) => q::query(DETECTED_SQL)
        .bind(episode_ids)
        .fetch_all(pool).await.map_err(|e| e.to_string())?
        .into_iter().map(|r| (
            r.try_get::<i32, _>("episodeid").unwrap_or(0),
            r.try_get::<bool, _>("detected").unwrap_or(false),
            r.try_get::<Option<f64>, _>("audioduration").ok().flatten(),
        )).collect(),
        mysql(pool) => {
            let marks = vec!["?"; episode_ids.len()].join(",");
            let sql = format!(
                "SELECT e.EpisodeID AS episodeid, COALESCE(e.AdsDetected, 0) AS detected, \
                 (SELECT t.AudioDuration FROM EpisodeTranscripts t WHERE t.EpisodeID = e.EpisodeID AND t.Status = 'complete' AND t.AudioDuration IS NOT NULL ORDER BY t.TranscriptID DESC LIMIT 1) AS audioduration \
                 FROM Episodes e WHERE e.EpisodeID IN ({marks})"
            );
            let mut query = sqlx::query(sqlx::AssertSqlSafe(sql.as_str()));
            for id in episode_ids {
                query = query.bind(*id);
            }
            query.fetch_all(pool).await.map_err(|e| e.to_string())?
                .into_iter().map(|r| (
                    r.try_get::<i32, _>("episodeid").unwrap_or(0),
                    r.try_get::<i64, _>("detected").map(|d| d != 0).unwrap_or(false),
                    r.try_get::<Option<f64>, _>("audioduration").ok().flatten(),
                )).collect()
        },
    });
    let mut summaries: HashMap<i32, AdSummary> = rows
        .into_iter()
        .map(|(id, detected, audio_duration)| (id, AdSummary { detected, audio_duration, ..AdSummary::default() }))
        .collect();
    let detected: Vec<i32> = summaries.iter().filter(|(_, s)| s.detected).map(|(id, _)| *id).collect();
    if detected.is_empty() {
        return Ok(summaries);
    }
    let ads: Vec<(i32, f64, Option<String>, bool)> = dialect_match!(db_pool, {
        pg(pool) => q::query(r#"
            SELECT s.episodeid, s.endtime - s.starttime AS seconds, r.status AS review_status,
                   COALESCE(p.adskipautoactivate, TRUE) AS auto_activate
            FROM "EpisodeSkipSegments" s
            JOIN "Episodes" e ON e.episodeid = s.episodeid
            LEFT JOIN "EpisodeAdSkipReview" r ON r.segmentid = s.segmentid AND r.userid = $2
            LEFT JOIN "Podcasts" p ON p.feedid = e.feedid AND p.userid = $2
            WHERE s.episodeid = ANY($1) AND s.kind = 'ad' AND s.source <> 'sponsorblock'
        "#)
        .bind(&detected[..]).bind(user_id)
        .fetch_all(pool).await.map_err(|e| e.to_string())?
        .into_iter().map(|r| (
            r.try_get::<i32, _>("episodeid").unwrap_or(0),
            r.try_get::<f64, _>("seconds").unwrap_or(0.0),
            r.try_get::<Option<String>, _>("review_status").ok().flatten(),
            r.try_get::<bool, _>("auto_activate").unwrap_or(true),
        )).collect(),
        mysql(pool) => {
            let marks = vec!["?"; detected.len()].join(",");
            let sql = format!(
                "SELECT s.EpisodeID AS episodeid, s.EndTime - s.StartTime AS seconds, r.Status AS review_status, \
                 COALESCE(p.AdSkipAutoActivate, 1) AS auto_activate \
                 FROM EpisodeSkipSegments s \
                 JOIN Episodes e ON e.EpisodeID = s.EpisodeID \
                 LEFT JOIN EpisodeAdSkipReview r ON r.SegmentID = s.SegmentID AND r.UserID = ? \
                 LEFT JOIN Podcasts p ON p.FeedID = e.FeedID AND p.UserID = ? \
                 WHERE s.EpisodeID IN ({marks}) AND s.Kind = 'ad' AND s.Source <> 'sponsorblock'"
            );
            let mut query = sqlx::query(sqlx::AssertSqlSafe(sql.as_str())).bind(user_id).bind(user_id);
            for id in &detected {
                query = query.bind(*id);
            }
            query.fetch_all(pool).await.map_err(|e| e.to_string())?
                .into_iter().map(|r| (
                    r.try_get::<i32, _>("episodeid").unwrap_or(0),
                    r.try_get::<f64, _>("seconds").unwrap_or(0.0),
                    r.try_get::<Option<String>, _>("review_status").ok().flatten(),
                    r.try_get::<i8, _>("auto_activate").map(|v| v != 0).unwrap_or(true),
                )).collect()
        },
    });
    for (episode_id, seconds, review, auto_activate) in ads {
        let Some(summary) = summaries.get_mut(&episode_id) else { continue };
        let status = ad_status(review, auto_activate);
        summary.found += 1;
        if ad_skips(&status) {
            summary.count += 1;
            summary.seconds += seconds;
        } else if status == "pending" {
            summary.pending += 1;
        }
    }
    Ok(summaries)
}

/// [`episode_ad_summaries`], or none when they can't be read: episodes are shown without them.
pub async fn ad_summaries_or_none(db_pool: &DatabasePool, user_id: i32, episode_ids: &[i32]) -> HashMap<i32, AdSummary> {
    episode_ad_summaries(db_pool, user_id, episode_ids).await.unwrap_or_else(|e| {
        warn!("Could not read ad summaries: {e}");
        HashMap::new()
    })
}
