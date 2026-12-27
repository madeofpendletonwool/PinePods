//! SponsorBlock (#618, #1205): crowd-sourced sponsor, self-promotion, intro, ... times of YouTube
//! videos, stored as `EpisodeSkipSegments` rows (`Source='sponsorblock'`, `Kind` = the category)
//! for the players to skip.
//!
//! Nothing is asked about a video until a subscriber of its channel turns SponsorBlock on. A
//! request names only the first characters of the video id's hash, so the service can't tell which
//! of the matching videos is meant, and it is made on a schedule, not when something is played.
//! Every category is stored; what gets skipped is each user's choice, applied on read.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use chrono::{NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use tracing::{debug, info, warn};

use crate::config::{Config, DEFAULT_SPONSORBLOCK_API_URL};
use crate::database::dialect::dialect_match;
use crate::database::DatabasePool;
use crate::error::{AppError, AppResult};
use crate::services::ad_detection::{self, SkipSegmentView, KIND_AD};
use crate::services::media::MediaRef;

pub const SOURCE_SPONSORBLOCK: &str = "sponsorblock";

/// SponsorBlock's skippable categories.
pub const CATEGORIES: &[&str] = &[
    "sponsor", "selfpromo", "interaction", "intro", "outro", "preview", "hook", "filler", "music_offtopic",
];
/// Skipped until the user picks others.
pub const DEFAULT_CATEGORIES: &[&str] = &["sponsor", "selfpromo", "interaction"];

/// Hash characters sent; SponsorBlock recommends 4, which some hundred videos share.
const PREFIX_LEN: usize = 4;
/// Videos checked per scheduled run, one after another.
const BATCH: i64 = 50;
const TIMEOUT: Duration = Duration::from_secs(15);
/// A prefix's answer is around 50 KB.
const MAX_BYTES: usize = 4 * 1024 * 1024;
/// Segments this close together are skipped in one go.
const MERGE_GAP: f64 = 0.5;

const BACKOFF_FIRST: Duration = Duration::from_secs(10 * 60);
const BACKOFF_MAX: Duration = Duration::from_secs(6 * 60 * 60);

/// Failures in a row of each service address, and when it may be asked again.
static BACKOFF: LazyLock<Mutex<HashMap<String, (u32, std::time::Instant)>>> = LazyLock::new(Default::default);

/// Whether this server may ask SponsorBlock at all.
pub fn available(config: &Config) -> bool {
    config.api.sponsorblock_enabled && !config.demo.enabled
}

/// A user's SponsorBlock settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct SponsorBlockSettings {
    /// False when the server has SponsorBlock turned off (`SPONSORBLOCK_ENABLED=false`).
    pub available: bool,
    pub enabled: bool,
    /// Categories to skip: sponsor, selfpromo, interaction, intro, outro, preview, hook, filler,
    /// music_offtopic.
    pub categories: Vec<String>,
}

/// Known categories in their usual order without repeats; Err names one that isn't known.
pub fn normalize_categories(categories: &[String]) -> Result<Vec<String>, AppError> {
    if let Some(unknown) = categories.iter().find(|c| !CATEGORIES.contains(&c.as_str())) {
        return Err(AppError::bad_request(format!("Unknown SponsorBlock category: {unknown}")));
    }
    Ok(CATEGORIES.iter().filter(|c| categories.iter().any(|w| w == *c)).map(|c| c.to_string()).collect())
}

pub async fn get_settings(db: &DatabasePool, user_id: i32) -> AppResult<(bool, Vec<String>)> {
    let row: Option<(bool, Option<String>)> = dialect_match!(db, {
        pg(pool) => {
            q::query_as(r#"SELECT sponsorblockenabled, sponsorblockcategories FROM "UserSettings" WHERE userid = $1"#)
                .bind(user_id)
                .fetch_optional(pool)
                .await?
        },
        mysql(pool) => {
            sqlx::query_as("SELECT SponsorBlockEnabled, SponsorBlockCategories FROM UserSettings WHERE UserID = ?")
                .bind(user_id)
                .fetch_optional(pool)
                .await?
        },
    });
    let (enabled, categories) = row.unwrap_or((false, None));
    let categories = match categories {
        Some(list) => list.split(',').filter(|c| CATEGORIES.contains(c)).map(str::to_string).collect(),
        None => DEFAULT_CATEGORIES.iter().map(|c| c.to_string()).collect(),
    };
    Ok((enabled, categories))
}

/// Save the user's choice; `categories` left out keeps the stored ones.
pub async fn set_settings(db: &DatabasePool, user_id: i32, enabled: bool, categories: Option<&[String]>) -> AppResult<()> {
    let categories = categories.map(|c| c.join(","));
    dialect_match!(db, {
        pg(pool) => {
            q::query(r#"
                INSERT INTO "UserSettings" (userid, sponsorblockenabled, sponsorblockcategories, theme) VALUES ($1, $2, $3, 'Nordic')
                ON CONFLICT (userid) DO UPDATE SET sponsorblockenabled = EXCLUDED.sponsorblockenabled,
                    sponsorblockcategories = COALESCE(EXCLUDED.sponsorblockcategories, "UserSettings".sponsorblockcategories)
            "#)
            .bind(user_id)
            .bind(enabled)
            .bind(&categories)
            .execute(pool)
            .await?;
        },
        mysql(pool) => {
            sqlx::query("
                INSERT INTO UserSettings (UserID, SponsorBlockEnabled, SponsorBlockCategories, Theme) VALUES (?, ?, ?, 'Nordic')
                ON DUPLICATE KEY UPDATE SponsorBlockEnabled = VALUES(SponsorBlockEnabled),
                    SponsorBlockCategories = COALESCE(VALUES(SponsorBlockCategories), SponsorBlockCategories)
            ")
            .bind(user_id)
            .bind(enabled)
            .bind(&categories)
            .execute(pool)
            .await?;
        },
    });
    Ok(())
}

/// Everything to skip in a video, in playing order: the ads AI found, each with this user's say on
/// it, and SponsorBlock's segments when it is `available`. The two can overlap. The caller checks
/// that the video is the user's.
pub async fn video_segments(db: &DatabasePool, user_id: i32, video_id: i32, available: bool) -> AppResult<Vec<SkipSegmentView>> {
    let mut segments = ad_detection::get_episode_skip_segments_for_user(db, user_id, MediaRef::Video(video_id))
        .await
        .map_err(|e| AppError::internal(&e))?;
    if available {
        let kept: Vec<(f64, f64)> = segments
            .iter()
            .filter(|s| s.status.as_deref() == Some("rejected"))
            .map(|s| (s.start_time, s.end_time))
            .collect();
        segments.extend(segments_for_user(db, user_id, video_id, &kept).await?);
        segments.sort_by(|a, b| a.start_time.total_cmp(&b.start_time));
    }
    Ok(segments)
}

/// Whether the user chose to hear this part: at least half of it is in ads they told us to keep.
fn is_kept(start: f64, end: f64, kept: &[(f64, f64)]) -> bool {
    let covered: f64 = kept.iter().map(|(s, e)| (e.min(end) - s.max(start)).max(0.0)).sum();
    covered > 0.0 && covered >= (end - start) / 2.0
}

/// SponsorBlock's segments this user skips, in the shape the players already skip ads in. Empty
/// unless the user turned it on.
async fn segments_for_user(
    db: &DatabasePool,
    user_id: i32,
    video_id: i32,
    kept: &[(f64, f64)],
) -> AppResult<Vec<SkipSegmentView>> {
    let (enabled, categories) = get_settings(db, user_id).await?;
    if !enabled || categories.is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<(i32, String, f64, f64)> = dialect_match!(db, {
        pg(pool) => {
            q::query_as(r#"
                SELECT segmentid, kind, starttime, endtime FROM "EpisodeSkipSegments"
                WHERE videoid = $1 AND source = $2 ORDER BY starttime, segmentid
            "#)
            .bind(video_id)
            .bind(SOURCE_SPONSORBLOCK)
            .fetch_all(pool)
            .await?
        },
        mysql(pool) => {
            sqlx::query_as("
                SELECT SegmentID, Kind, StartTime, EndTime FROM EpisodeSkipSegments
                WHERE VideoID = ? AND Source = ? ORDER BY StartTime, SegmentID
            ")
            .bind(video_id)
            .bind(SOURCE_SPONSORBLOCK)
            .fetch_all(pool)
            .await?
        },
    });
    let wanted = rows
        .into_iter()
        .filter(|(_, category, start, end)| categories.contains(category) && !is_kept(*start, *end, kept))
        .map(|(segment_id, category, start_time, end_time)| SkipSegmentView {
            segment_id,
            kind: KIND_AD.to_string(),
            start_time,
            end_time,
            source: SOURCE_SPONSORBLOCK.to_string(),
            status: Some("active".to_string()),
            category: Some(category),
        });
    Ok(merge(wanted))
}

/// Join overlapping and adjoining segments (sorted by start), so one seek skips them. A joined
/// segment keeps the first one's id and category.
fn merge(segments: impl Iterator<Item = SkipSegmentView>) -> Vec<SkipSegmentView> {
    let mut merged: Vec<SkipSegmentView> = Vec::new();
    for segment in segments {
        match merged.last_mut() {
            Some(last) if segment.start_time <= last.end_time + MERGE_GAP => {
                last.end_time = last.end_time.max(segment.end_time);
            }
            _ => merged.push(segment),
        }
    }
    merged
}

#[derive(Debug, Clone, PartialEq)]
struct Segment {
    category: String,
    start: f64,
    end: f64,
}

/// How long after this check to look again: often while a video is new, since segments are
/// usually submitted within hours, then daily for two weeks. None: this was the last check.
fn recheck_after(age: chrono::Duration) -> Option<chrono::Duration> {
    let hours = chrono::Duration::hours;
    match age {
        a if a < hours(6) => Some(hours(1)),
        a if a < hours(24) => Some(hours(3)),
        a if a < hours(3 * 24) => Some(hours(12)),
        a if a < hours(14 * 24) => Some(hours(24)),
        _ => None,
    }
}

/// Whether a segment submitted for a video of `submitted` seconds fits one of `ours` (whole
/// seconds, or a hair off after conversion). An edited or re-uploaded video has another length,
/// and its old times would skip the wrong part. Unknown lengths pass.
fn length_fits(submitted: f64, ours: f64, segment_length: f64) -> bool {
    if submitted <= 0.0 || ours <= 0.0 {
        return true;
    }
    let diff = (submitted - ours).abs();
    diff <= 2.0 || (diff < 5.0 && diff < segment_length * 0.05)
}

/// The usable segments of `video_id` in a hash-prefix answer, which covers other videos too.
fn parse_segments(body: &[u8], video_id: &str, duration: i32) -> Result<Vec<Segment>, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Submitted {
        category: String,
        action_type: Option<String>,
        segment: (f64, f64),
        #[serde(default)]
        video_duration: f64,
    }
    let videos: Vec<serde_json::Value> = serde_json::from_slice(body).map_err(|e| format!("unreadable answer: {e}"))?;
    let duration = f64::from(duration);
    let mut segments: Vec<Segment> = videos
        .iter()
        .filter(|v| v["videoID"].as_str() == Some(video_id))
        .filter_map(|v| v["segments"].as_array())
        .flatten()
        .filter_map(|s| Submitted::deserialize(s).ok())
        .filter(|s| {
            let (start, end) = s.segment;
            CATEGORIES.contains(&s.category.as_str())
                && s.action_type.as_deref().map_or(true, |a| a == "skip")
                && start >= 0.0
                && end - start >= 0.5
                && (duration <= 0.0 || start < duration)
                && length_fits(s.video_duration, duration, end - start)
        })
        .map(|s| Segment { category: s.category, start: s.segment.0, end: s.segment.1 })
        .collect();
    segments.sort_by(|a, b| a.start.total_cmp(&b.start));
    Ok(segments)
}

struct Unavailable {
    reason: String,
    retry_after: Option<Duration>,
}

impl From<String> for Unavailable {
    fn from(reason: String) -> Self {
        Unavailable { reason, retry_after: None }
    }
}

/// Ask for a video's segments by hash prefix. 404 means nobody has submitted any yet.
async fn fetch(base_url: &str, video_id: &str, duration: i32) -> Result<Vec<Segment>, Unavailable> {
    let hash = crate::services::http::content_hash(video_id);
    let url = format!("{}/api/skipSegments/{}", base_url, &hash[..PREFIX_LEN]);
    // An address the admin set may be a mirror on the LAN.
    let client = if base_url == DEFAULT_SPONSORBLOCK_API_URL {
        crate::services::http::feed_client()
    } else {
        crate::services::http::service_client()
    };
    let categories = serde_json::json!(CATEGORIES).to_string();
    let mut resp = client
        .get(&url)
        .query(&[("categories", categories.as_str()), ("actionTypes", r#"["skip"]"#), ("service", "YouTube")])
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|e| e.without_url().to_string())?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(Vec::new());
    }
    if !resp.status().is_success() {
        let retry_after = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| crate::services::http::parse_retry_after(v, Utc::now()));
        return Err(Unavailable { reason: format!("HTTP {}", resp.status().as_u16()), retry_after });
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.without_url().to_string())? {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_BYTES {
            return Err("the answer is too large".to_string().into());
        }
    }
    Ok(parse_segments(&body, video_id, duration)?)
}

struct DueVideo {
    youtube_id: String,
    duration: i32,
    published: Option<NaiveDateTime>,
}

/// Videos to check now, newest first, among the channels of users who turned SponsorBlock on.
async fn due(db: &DatabasePool, now: NaiveDateTime) -> AppResult<Vec<DueVideo>> {
    let rows: Vec<(String, Option<i32>, Option<NaiveDateTime>)> = dialect_match!(db, {
        pg(pool) => {
            let rows = q::query(r#"
                SELECT v.youtubevideoid AS youtubeid, MAX(v.duration) AS duration, MAX(v.publishedat) AS published
                FROM "YouTubeVideos" v
                JOIN "Podcasts" p ON p.podcastid = v.podcastid
                JOIN "UserSettings" s ON s.userid = p.userid
                WHERE s.sponsorblockenabled = TRUE AND p.subscribed = TRUE AND v.youtubevideoid IS NOT NULL
                  AND (v.sponsorblocknextcheck <= $1
                       OR (v.sponsorblocknextcheck IS NULL AND v.sponsorblockcheckedat IS NULL))
                GROUP BY v.youtubevideoid
                ORDER BY MAX(v.publishedat) DESC LIMIT $2
            "#)
            .bind(now)
            .bind(BATCH)
            .fetch_all(pool)
            .await?;
            let mut out = Vec::with_capacity(rows.len());
            for r in rows {
                out.push((r.try_get("youtubeid")?, r.try_get("duration")?, r.try_get("published")?));
            }
            out
        },
        mysql(pool) => {
            let rows = sqlx::query("
                SELECT v.YouTubeVideoID AS youtubeid, MAX(v.Duration) AS duration, CAST(MAX(v.PublishedAt) AS DATETIME) AS published
                FROM YouTubeVideos v
                JOIN Podcasts p ON p.PodcastID = v.PodcastID
                JOIN UserSettings s ON s.UserID = p.UserID
                WHERE s.SponsorBlockEnabled = TRUE AND p.Subscribed = TRUE AND v.YouTubeVideoID IS NOT NULL
                  AND (v.SponsorBlockNextCheck <= ?
                       OR (v.SponsorBlockNextCheck IS NULL AND v.SponsorBlockCheckedAt IS NULL))
                GROUP BY v.YouTubeVideoID
                ORDER BY MAX(v.PublishedAt) DESC LIMIT ?
            ")
            .bind(now)
            .bind(BATCH)
            .fetch_all(pool)
            .await?;
            let mut out = Vec::with_capacity(rows.len());
            for r in rows {
                out.push((r.try_get("youtubeid")?, r.try_get("duration")?, r.try_get("published")?));
            }
            out
        },
    });
    Ok(rows
        .into_iter()
        .map(|(youtube_id, duration, published)| DueVideo { youtube_id, duration: duration.unwrap_or(0), published })
        .collect())
}

/// Replace a video's segments, for every subscriber's row of it, and note when to look again.
async fn store(
    db: &DatabasePool,
    youtube_id: &str,
    segments: &[Segment],
    now: NaiveDateTime,
    next_check: Option<NaiveDateTime>,
) -> AppResult<()> {
    dialect_match!(db, {
        pg(pool) => {
            let mut tx = q::begin(pool).await?;
            q::query(r#"
                DELETE FROM "EpisodeSkipSegments"
                WHERE source = $1 AND videoid IN (SELECT videoid FROM "YouTubeVideos" WHERE youtubevideoid = $2)
            "#)
            .bind(SOURCE_SPONSORBLOCK)
            .bind(youtube_id)
            .execute(&mut *tx)
            .await?;
            for s in segments {
                q::query(r#"
                    INSERT INTO "EpisodeSkipSegments" (videoid, kind, starttime, endtime, source)
                    SELECT videoid, CAST($1 AS TEXT), CAST($2 AS DOUBLE PRECISION), CAST($3 AS DOUBLE PRECISION), CAST($4 AS TEXT)
                    FROM "YouTubeVideos" WHERE youtubevideoid = $5
                "#)
                .bind(&s.category)
                .bind(s.start)
                .bind(s.end)
                .bind(SOURCE_SPONSORBLOCK)
                .bind(youtube_id)
                .execute(&mut *tx)
                .await?;
            }
            q::query(r#"UPDATE "YouTubeVideos" SET sponsorblockcheckedat = $1, sponsorblocknextcheck = $2 WHERE youtubevideoid = $3"#)
                .bind(now)
                .bind(next_check)
                .bind(youtube_id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
        },
        mysql(pool) => {
            let mut tx = pool.begin().await?;
            sqlx::query("
                DELETE FROM EpisodeSkipSegments
                WHERE Source = ? AND VideoID IN (SELECT VideoID FROM YouTubeVideos WHERE YouTubeVideoID = ?)
            ")
            .bind(SOURCE_SPONSORBLOCK)
            .bind(youtube_id)
            .execute(&mut *tx)
            .await?;
            for s in segments {
                sqlx::query("
                    INSERT INTO EpisodeSkipSegments (VideoID, Kind, StartTime, EndTime, Source)
                    SELECT VideoID, ?, ?, ?, ? FROM YouTubeVideos WHERE YouTubeVideoID = ?
                ")
                .bind(&s.category)
                .bind(s.start)
                .bind(s.end)
                .bind(SOURCE_SPONSORBLOCK)
                .bind(youtube_id)
                .execute(&mut *tx)
                .await?;
            }
            sqlx::query("UPDATE YouTubeVideos SET SponsorBlockCheckedAt = ?, SponsorBlockNextCheck = ? WHERE YouTubeVideoID = ?")
                .bind(now)
                .bind(next_check)
                .bind(youtube_id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
        },
    });
    Ok(())
}

/// Leave a video whose check failed for later, so it doesn't keep others waiting.
async fn postpone(db: &DatabasePool, youtube_id: &str, until: NaiveDateTime) -> AppResult<()> {
    dialect_match!(db, {
        pg(pool) => {
            q::query(r#"UPDATE "YouTubeVideos" SET sponsorblocknextcheck = $1 WHERE youtubevideoid = $2"#)
                .bind(until)
                .bind(youtube_id)
                .execute(pool)
                .await?;
        },
        mysql(pool) => {
            sqlx::query("UPDATE YouTubeVideos SET SponsorBlockNextCheck = ? WHERE YouTubeVideoID = ?")
                .bind(until)
                .bind(youtube_id)
                .execute(pool)
                .await?;
        },
    });
    Ok(())
}

fn backoff_delay(failures: u32, retry_after: Option<Duration>) -> Duration {
    let delay = BACKOFF_FIRST.saturating_mul(1 << (failures.saturating_sub(1)).min(10)).min(BACKOFF_MAX);
    delay.max(retry_after.unwrap_or_default())
}

/// The scheduled run: check the videos that are due. A failure ends the run and keeps the service
/// alone for a while, longer each time.
pub async fn run_due(db: &DatabasePool, config: &Config) -> AppResult<()> {
    if !available(config) {
        return Ok(());
    }
    let base_url = config.api.sponsorblock_api_url.trim_end_matches('/');
    let paused = BACKOFF.lock().unwrap().get(base_url).is_some_and(|(_, until)| std::time::Instant::now() < *until);
    if paused {
        debug!("SponsorBlock failed recently, not asking yet");
        return Ok(());
    }
    let now = Utc::now().naive_utc();
    let (mut checked, mut found) = (0, 0);
    for video in due(db, now).await? {
        match fetch(base_url, &video.youtube_id, video.duration).await {
            Ok(segments) => {
                BACKOFF.lock().unwrap().remove(base_url);
                let next = video.published.and_then(|p| recheck_after(now - p)).map(|wait| now + wait);
                store(db, &video.youtube_id, &segments, now, next).await?;
                checked += 1;
                found += usize::from(!segments.is_empty());
            }
            Err(e) => {
                let delay = {
                    let mut backoff = BACKOFF.lock().unwrap();
                    let failures = backoff.get(base_url).map_or(0, |(n, _)| *n) + 1;
                    let delay = backoff_delay(failures, e.retry_after);
                    backoff.insert(base_url.to_string(), (failures, std::time::Instant::now() + delay));
                    delay
                };
                warn!("SponsorBlock request failed ({}), trying again in {} minutes", e.reason, delay.as_secs() / 60);
                postpone(db, &video.youtube_id, now + chrono::Duration::hours(1)).await?;
                break;
            }
        }
    }
    if found > 0 {
        info!("SponsorBlock: segments for {} of {} videos checked", found, checked);
    } else if checked > 0 {
        debug!("SponsorBlock: no segments for the {} videos checked", checked);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(segments: serde_json::Value) -> Vec<u8> {
        serde_json::json!([
            { "videoID": "other", "segments": [{ "category": "sponsor", "actionType": "skip", "segment": [1, 9], "videoDuration": 600 }] },
            { "videoID": "mine", "segments": segments },
        ])
        .to_string()
        .into_bytes()
    }

    #[test]
    fn takes_only_the_videos_own_skippable_segments() {
        let body = answer(serde_json::json!([
            { "category": "outro", "actionType": "skip", "segment": [580.5, 600.2], "videoDuration": 600.2 },
            { "category": "sponsor", "actionType": "skip", "segment": [30, 60.25], "videoDuration": 0 },
            { "category": "sponsor", "actionType": "mute", "segment": [70, 80], "videoDuration": 600 },
            { "category": "poi_highlight", "actionType": "skip", "segment": [90, 95], "videoDuration": 600 },
            { "category": "intro", "actionType": "skip", "segment": [10, 10], "videoDuration": 600 },
            { "category": "intro", "actionType": "skip", "segment": [900, 910], "videoDuration": 0 },
            { "category": "intro", "actionType": "skip", "segment": "nonsense" },
        ]));
        let segments = parse_segments(&body, "mine", 600).unwrap();
        assert_eq!(segments, vec![
            Segment { category: "sponsor".into(), start: 30.0, end: 60.25 },
            Segment { category: "outro".into(), start: 580.5, end: 600.2 },
        ]);
        assert!(parse_segments(&body, "absent", 600).unwrap().is_empty());
        assert!(parse_segments(b"<html>", "mine", 600).is_err());
    }

    #[test]
    fn segments_for_another_length_are_refused() {
        assert!(length_fits(600.9, 600.0, 30.0));
        assert!(!length_fits(650.0, 600.0, 30.0), "the video was cut since");
        assert!(length_fits(604.0, 600.0, 100.0) && !length_fits(604.0, 600.0, 30.0));
        assert!(length_fits(0.0, 600.0, 30.0) && length_fits(600.0, 0.0, 30.0));
    }

    #[test]
    fn new_videos_are_checked_most_often() {
        let hours = chrono::Duration::hours;
        assert_eq!(recheck_after(hours(-2)), Some(hours(1)), "a premiere dated ahead");
        assert_eq!(recheck_after(hours(2)), Some(hours(1)));
        assert_eq!(recheck_after(hours(10)), Some(hours(3)));
        assert_eq!(recheck_after(hours(48)), Some(hours(12)));
        assert_eq!(recheck_after(hours(24 * 10)), Some(hours(24)));
        assert_eq!(recheck_after(hours(24 * 15)), None);
    }

    #[test]
    fn backoff_grows_and_honours_retry_after() {
        let minutes = |m: u64| Duration::from_secs(m * 60);
        assert_eq!(backoff_delay(1, None), minutes(10));
        assert_eq!(backoff_delay(3, None), minutes(40));
        assert_eq!(backoff_delay(50, None), minutes(360));
        assert_eq!(backoff_delay(1, Some(minutes(90))), minutes(90));
    }

    #[test]
    fn overlapping_segments_become_one_skip() {
        let segment = |id, start_time, end_time| SkipSegmentView {
            segment_id: id,
            kind: KIND_AD.into(),
            start_time,
            end_time,
            source: SOURCE_SPONSORBLOCK.into(),
            status: Some("active".into()),
            category: Some("sponsor".into()),
        };
        let merged = merge([segment(1, 10.0, 30.0), segment(2, 20.0, 25.0), segment(3, 30.3, 40.0), segment(4, 50.0, 60.0)].into_iter());
        let ranges: Vec<_> = merged.iter().map(|s| (s.segment_id, s.start_time, s.end_time)).collect();
        assert_eq!(ranges, vec![(1, 10.0, 40.0), (4, 50.0, 60.0)]);
    }

    #[test]
    fn categories_are_checked_and_ordered() {
        let list = |c: &[&str]| c.iter().map(|c| c.to_string()).collect::<Vec<_>>();
        assert_eq!(normalize_categories(&list(&["intro", "sponsor", "intro"])).unwrap(), list(&["sponsor", "intro"]));
        assert!(normalize_categories(&[]).unwrap().is_empty());
        assert!(normalize_categories(&list(&["sponsor", "chapter"])).is_err());
        assert!(CATEGORIES.join(",").len() <= 255);
    }
}
