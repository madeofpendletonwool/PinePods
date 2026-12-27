//! A YouTube video has a row for every subscriber, but its audio is the same for all of them, so
//! what AI made of it for one is copied to the others instead of being made (and paid for) again.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, Weak};

use crate::database::DatabasePool;
use crate::error::AppResult;
use crate::services::ad_detection::SOURCE_AD;
use crate::services::people::sql::{execute, fetch_all, fetch_optional};
use crate::services::transcription::SOURCE_GENERATED;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Work {
    Transcript,
    Ads,
}

type Turns = Mutex<HashMap<(Work, String), Weak<tokio::sync::Mutex<()>>>>;
static TURNS: LazyLock<Turns> = LazyLock::new(Default::default);

/// Wait until nobody else does this work on the video. Hold the result while doing it.
pub async fn turn(db: &DatabasePool, video_id: i32, work: Work) -> AppResult<Option<tokio::sync::OwnedMutexGuard<()>>> {
    let Some(youtube_id) = youtube_id(db, video_id).await? else { return Ok(None) };
    let lock = {
        let mut turns = TURNS.lock().unwrap_or_else(|e| e.into_inner());
        turns.retain(|_, lock| lock.strong_count() > 0);
        let known = turns.get(&(work, youtube_id.clone())).and_then(Weak::upgrade);
        known.unwrap_or_else(|| {
            let lock = Arc::new(tokio::sync::Mutex::new(()));
            turns.insert((work, youtube_id), Arc::downgrade(&lock));
            lock
        })
    };
    Ok(Some(lock.lock_owned().await))
}

/// The id YouTube gave the video.
pub async fn youtube_id(db: &DatabasePool, video_id: i32) -> AppResult<Option<String>> {
    Ok(fetch_optional!(
        db,
        r#"SELECT youtubevideoid AS youtubeid FROM "YouTubeVideos" WHERE videoid = $1"#,
        [video_id],
        |r| r.opt_str("youtubeid")?
    )
    .flatten())
}

/// Give the video another subscriber's finished transcript. False when there is none.
pub async fn copy_transcript(db: &DatabasePool, video_id: i32) -> AppResult<bool> {
    let Some(youtube_id) = youtube_id(db, video_id).await? else { return Ok(false) };
    let from = fetch_optional!(
        db,
        r#"SELECT t.transcriptid AS id FROM "EpisodeTranscripts" t JOIN "YouTubeVideos" v ON v.videoid = t.videoid
           WHERE v.youtubevideoid = $1 AND t.videoid <> $2 AND t.source = $3 AND t.status = 'complete'
           ORDER BY t.transcriptid DESC"#,
        [&youtube_id, video_id, SOURCE_GENERATED],
        |r| r.int("id")? as i32
    );
    let Some(from) = from else { return Ok(false) };
    execute!(
        db,
        r#"DELETE FROM "EpisodeTranscripts" WHERE videoid = $1 AND source = $2"#,
        [video_id, SOURCE_GENERATED]
    );
    let copied = execute!(
        db,
        r#"INSERT INTO "EpisodeTranscripts"
               (videoid, source, language, model, transcripttext, segments, status, audiofingerprint, audioduration, audiosource)
           SELECT v.videoid, t.source, t.language, t.model, t.transcripttext, t.segments, t.status,
                  t.audiofingerprint, t.audioduration, t.audiosource
           FROM "EpisodeTranscripts" t JOIN "YouTubeVideos" v ON v.videoid = $1
           WHERE t.transcriptid = $2"#,
        [video_id, from]
    );
    Ok(copied > 0)
}

/// The ads found in the video for another subscriber; None when nobody's was scanned.
pub async fn found_ads(db: &DatabasePool, video_id: i32) -> AppResult<Option<Vec<(f64, f64)>>> {
    let Some(youtube_id) = youtube_id(db, video_id).await? else { return Ok(None) };
    let scanned = fetch_optional!(
        db,
        r#"SELECT videoid AS id FROM "YouTubeVideos"
           WHERE youtubevideoid = $1 AND videoid <> $2 AND adsdetected = TRUE ORDER BY videoid"#,
        [&youtube_id, video_id],
        |r| r.int("id")? as i32
    );
    let Some(scanned) = scanned else { return Ok(None) };
    use sqlx::Row;
    Ok(Some(fetch_all!(
        db,
        r#"SELECT starttime AS starts, endtime AS ends FROM "EpisodeSkipSegments"
           WHERE videoid = $1 AND source = $2 ORDER BY starttime"#,
        [scanned, SOURCE_AD],
        |r| (r.try_get::<f64, _>("starts")?, r.try_get::<f64, _>("ends")?)
    )))
}
