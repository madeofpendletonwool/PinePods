// YouTube channels are shared like the podcasts in `pinepods_feed`: under the channel's Pinepods
// feed, whose items are the videos' stream links (`.../api/data/stream/{video}?api_key=..&type=youtube
// &user_id=..`), also their GUIDs. Videos aren't episodes, so their log rows carry no EpisodeID and
// are known by the stream link; an action naming one of the user's videos that way is applied to
// it directly (see `apply_resolved`), never by the resolver or rematch.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, NaiveDateTime, Utc};
use sqlx::{MySqlConnection, Row};

use super::db::{self, EpisodeForEvent, LocalEpisodeState};
use super::pinepods_feed::{feed_url, parse_video_url, video_url};
use super::ResolveKey;
use crate::database::dialect::{dialect_fn, dialect_match};
use crate::database::DatabasePool;
use crate::error::AppResult;

/// For each key naming one of the user's videos by its stream link (episode URL or GUID), that
/// video.
pub async fn stream_videos(db: &DatabasePool, user_id: i32, keys: &[ResolveKey<'_>]) -> AppResult<Vec<Option<i32>>> {
    let named: Vec<Option<i32>> = keys
        .iter()
        .map(|k| {
            [Some(k.episode_url), k.guid]
                .into_iter()
                .flatten()
                .find_map(parse_video_url)
                .filter(|(_, u)| *u == user_id)
                .map(|(v, _)| v)
        })
        .collect();
    let ids: Vec<i32> = named.iter().flatten().copied().collect::<HashSet<_>>().into_iter().collect();
    if ids.is_empty() {
        return Ok(named);
    }
    let mine = db.sync_user_video_ids(user_id, &ids).await?;
    Ok(named.into_iter().map(|id| id.filter(|id| mine.contains(id))).collect())
}

/// What an event of a video is logged as: its channel's Pinepods feed and the video's stream link.
/// None when the channel isn't shared (see `pinepods_feed::event_urls`).
fn video_for_event(
    user_id: i32,
    video_id: i32,
    podcast_id: i32,
    duration: Option<i32>,
    rss: bool,
    key: Option<String>,
) -> Option<EpisodeForEvent> {
    let base = crate::config::server_url()?;
    let key = key.filter(|k| rss && !k.is_empty())?;
    let url = video_url(&base, video_id, &key, user_id);
    let feed_url = feed_url(&base, user_id, &key, podcast_id);
    Some(EpisodeForEvent { feed_url, episode_url: url.clone(), guid: Some(url), duration, shared: true })
}

dialect_fn!([pg_video_for_event, lite_video_for_event]
    pub async fn(conn: &mut q::Conn, user_id: i32, video_id: i32) -> AppResult<Option<EpisodeForEvent>> {
    let row = q::query(
        r#"SELECT p.podcastid, v.duration, COALESCE(u.enablerssfeeds, FALSE) AS rss,
                  (SELECT k.rsskey FROM "RssKeys" k
                   WHERE k.userid = p.userid
                     AND EXISTS (SELECT 1 FROM "RssKeyMap" m
                                 WHERE m.rsskeyid = k.rsskeyid AND m.podcastid = p.podcastid)
                     AND NOT EXISTS (SELECT 1 FROM "RssKeyMap" m
                                     WHERE m.rsskeyid = k.rsskeyid AND m.podcastid <> p.podcastid)
                   ORDER BY k.rsskeyid LIMIT 1) AS rsskey
           FROM "YouTubeVideos" v JOIN "Podcasts" p ON p.podcastid = v.podcastid
           LEFT JOIN "Users" u ON u.userid = p.userid
           WHERE v.videoid = $1 AND p.userid = $2"#,
    )
    .bind(video_id)
    .bind(user_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(row) = row else { return Ok(None) };
    Ok(video_for_event(
        user_id,
        video_id,
        row.try_get("podcastid")?,
        row.try_get("duration")?,
        row.try_get("rss")?,
        row.try_get("rsskey")?,
    ))
});

pub async fn mysql_video_for_event(
    conn: &mut MySqlConnection,
    user_id: i32,
    video_id: i32,
) -> AppResult<Option<EpisodeForEvent>> {
    let row = sqlx::query(
        "SELECT p.PodcastID, v.Duration, CAST(COALESCE(u.EnableRSSFeeds, 0) AS SIGNED) AS rss,
                (SELECT k.RssKey FROM RssKeys k
                 WHERE k.UserID = p.UserID
                   AND EXISTS (SELECT 1 FROM RssKeyMap m
                               WHERE m.RssKeyID = k.RssKeyID AND m.PodcastID = p.PodcastID)
                   AND NOT EXISTS (SELECT 1 FROM RssKeyMap m
                                   WHERE m.RssKeyID = k.RssKeyID AND m.PodcastID <> p.PodcastID)
                 ORDER BY k.RssKeyID LIMIT 1) AS rsskey
         FROM YouTubeVideos v JOIN Podcasts p ON p.PodcastID = v.PodcastID
         LEFT JOIN Users u ON u.UserID = p.UserID
         WHERE v.VideoID = ? AND p.UserID = ?",
    )
    .bind(video_id)
    .bind(user_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(row) = row else { return Ok(None) };
    Ok(video_for_event(
        user_id,
        video_id,
        row.try_get("PodcastID")?,
        row.try_get("Duration")?,
        row.try_get::<i64, _>("rss")? != 0,
        row.try_get("rsskey")?,
    ))
}

impl DatabasePool {
    /// Of `video_ids`, those in one of the user's channels.
    async fn sync_user_video_ids(&self, user_id: i32, video_ids: &[i32]) -> AppResult<HashSet<i32>> {
        let ids: Vec<i32> = dialect_match!(self, {
            pg(pool) => q::query_scalar(
                r#"SELECT v.videoid FROM "YouTubeVideos" v JOIN "Podcasts" p ON p.podcastid = v.podcastid
                   WHERE p.userid = $1 AND v.videoid = ANY($2)"#,
            )
            .bind(user_id)
            .bind(video_ids)
            .fetch_all(pool)
            .await?,
            mysql(pool) => {
                let sql = format!(
                    "SELECT v.VideoID FROM YouTubeVideos v JOIN Podcasts p ON p.PodcastID = v.PodcastID
                     WHERE p.UserID = ? AND v.VideoID IN ({})",
                    vec!["?"; video_ids.len()].join(", ")
                );
                let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(user_id);
                for id in video_ids {
                    q = q.bind(id);
                }
                q.fetch_all(pool).await?
            },
        });
        Ok(ids.into_iter().collect())
    }

    /// Local state of `video_ids` for `user_id`, like `sync_local_states`; videos that aren't the
    /// user's are left out.
    pub async fn sync_local_video_states(
        &self,
        user_id: i32,
        video_ids: &[i32],
    ) -> AppResult<HashMap<i32, LocalEpisodeState>> {
        let mut out = HashMap::new();
        if video_ids.is_empty() {
            return Ok(out);
        }
        let state = |duration, completed, position, date: Option<NaiveDateTime>| LocalEpisodeState {
            duration,
            completed,
            position,
            listen_date: date.map(|d| d.and_utc()),
        };
        dialect_match!(self, {
            pg(pool) => {
                let rows = q::query(
                    r#"SELECT v.videoid, v.duration, COALESCE(v.completed, FALSE) AS completed, h.listenduration,
                              h.listendate
                       FROM "YouTubeVideos" v
                       JOIN "Podcasts" p ON p.podcastid = v.podcastid AND p.userid = $1
                       LEFT JOIN "UserVideoHistory" h ON h.videoid = v.videoid AND h.userid = $1
                       WHERE v.videoid = ANY($2)"#,
                )
                .bind(user_id)
                .bind(video_ids)
                .fetch_all(pool)
                .await?;
                for r in rows {
                    let s = state(
                        r.try_get("duration")?,
                        r.try_get::<Option<bool>, _>("completed")?.unwrap_or(false),
                        r.try_get("listenduration")?,
                        r.try_get("listendate")?,
                    );
                    out.insert(r.try_get("videoid")?, s);
                }
            },
            mysql(pool) => {
                for chunk in video_ids.chunks(1000) {
                    let sql = format!(
                        "SELECT v.VideoID, v.Duration, CAST(COALESCE(v.Completed, 0) AS SIGNED) AS Completed,
                                h.ListenDuration, CAST(h.ListenDate AS DATETIME) AS ListenDate
                         FROM YouTubeVideos v
                         JOIN Podcasts p ON p.PodcastID = v.PodcastID AND p.UserID = ?
                         LEFT JOIN UserVideoHistory h ON h.VideoID = v.VideoID AND h.UserID = ?
                         WHERE v.VideoID IN ({})",
                        vec!["?"; chunk.len()].join(",")
                    );
                    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql)).bind(user_id).bind(user_id);
                    for id in chunk {
                        q = q.bind(id);
                    }
                    for r in q.fetch_all(pool).await? {
                        let s = state(
                            r.try_get("Duration")?,
                            r.try_get::<i64, _>("Completed")? != 0,
                            r.try_get("ListenDuration")?,
                            r.try_get("ListenDate")?,
                        );
                        out.insert(r.try_get("VideoID")?, s);
                    }
                }
            },
        });
        Ok(out)
    }

    /// `sync_set_listen_date` for a video's `UserVideoHistory` row.
    pub async fn sync_set_video_listen_date(&self, user_id: i32, video_id: i32, at: DateTime<Utc>) -> AppResult<()> {
        let at = at.naive_utc();
        dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "UserVideoHistory" SET listendate = $1 WHERE userid = $2 AND videoid = $3"#)
                    .bind(at)
                    .bind(user_id)
                    .bind(video_id)
                    .execute(pool)
                    .await?;
            },
            mysql(pool) => {
                sqlx::query("UPDATE UserVideoHistory SET ListenDate = ? WHERE UserID = ? AND VideoID = ?")
                    .bind(at)
                    .bind(user_id)
                    .bind(video_id)
                    .execute(pool)
                    .await?;
            },
        });
        Ok(())
    }

    /// One channel's part of publishing (see `pinepods_feed::publish_state`): its videos' state
    /// under the Pinepods feed address, each by its stream link (`prefix` + video id + `suffix`)
    /// as episode URL and GUID. A video's state is already logged when a Pinepods row for its link
    /// is at or after the history row's time.
    pub(super) async fn sync_publish_pinepods_videos(
        &self,
        user_id: i32,
        podcast_id: i32,
        feed_url: &str,
        prefix: &str,
        suffix: &str,
    ) -> AppResult<u64> {
        Ok(dialect_match!(self, {
            pg(pool) => {
                let mut tx = q::begin(pool).await?;
                q::pick(db::pg_lock_targets_shared, db::lite_lock_targets_shared)(&mut tx, user_id).await?;
                let device = q::pick(db::pg_pinepods_device, db::lite_pinepods_device)(&mut tx, user_id).await?;
                let n = q::query(
                    r#"INSERT INTO "GpodderSyncEpisodeActions"
                         (userid, deviceid, podcasturl, episodeurl, action, timestamp, serverts, started,
                          position, total, guid, origin)
                       SELECT $1, $2, $4, s.url, 'play', s.ts, n.t, 0, s.pos,
                              GREATEST(COALESCE(NULLIF(s.duration, 0), s.pos), s.pos), s.url, 'pinepods'
                       FROM (
                           SELECT CONCAT(CAST($5 AS TEXT), CAST(v.videoid AS TEXT), CAST($6 AS TEXT)) AS url,
                                  v.duration,
                                  CASE WHEN COALESCE(v.completed, FALSE) AND COALESCE(v.duration, 0) > 0
                                       THEN v.duration ELSE COALESCE(h.listenduration, 0) END AS pos,
                                  COALESCE(FLOOR(EXTRACT(EPOCH FROM h.listendate))::BIGINT, 0) AS ts
                           FROM "YouTubeVideos" v
                           JOIN "Podcasts" p ON p.podcastid = v.podcastid
                           LEFT JOIN "UserVideoHistory" h ON h.videoid = v.videoid AND h.userid = $1
                           WHERE p.userid = $1 AND p.podcastid = $3
                       ) s, (SELECT FLOOR(EXTRACT(EPOCH FROM CLOCK_TIMESTAMP()))::BIGINT AS t) n
                       WHERE s.pos > 0
                         AND NOT EXISTS (SELECT 1 FROM "GpodderSyncEpisodeActions" a
                                         WHERE a.userid = $1 AND a.podcasturl = $4 AND a.episodeurl = s.url
                                           AND a.episodeid IS NULL AND a.origin = 'pinepods'
                                           AND a.timestamp >= s.ts)"#,
                )
                .bind(user_id)
                .bind(device)
                .bind(podcast_id)
                .bind(feed_url)
                .bind(prefix)
                .bind(suffix)
                .execute(&mut *tx)
                .await?
                .rows_affected();
                tx.commit().await?;
                n
            },
            mysql(pool) => {
                let mut tx = pool.begin().await?;
                db::mysql_lock_targets_shared(&mut tx, user_id).await?;
                let device = db::mysql_pinepods_device(&mut tx, user_id).await?;
                let n = sqlx::query(
                    "INSERT INTO GpodderSyncEpisodeActions
                       (UserID, DeviceID, PodcastURL, EpisodeURL, Action, Timestamp, ServerTs, Started, Position, Total,
                        Guid, Origin)
                     SELECT ?, ?, ?, s.url, 'play', s.ts, UNIX_TIMESTAMP(), 0, s.pos,
                            GREATEST(COALESCE(NULLIF(s.duration, 0), s.pos), s.pos), s.url, 'pinepods'
                     FROM (
                         SELECT CONCAT(CAST(? AS CHAR), CAST(v.VideoID AS CHAR), CAST(? AS CHAR)) AS url,
                                v.Duration AS duration,
                                CASE WHEN COALESCE(v.Completed, 0) AND COALESCE(v.Duration, 0) > 0
                                     THEN v.Duration ELSE COALESCE(h.ListenDuration, 0) END AS pos,
                                COALESCE(TIMESTAMPDIFF(SECOND, '1970-01-01 00:00:00', h.ListenDate), 0) AS ts
                         FROM YouTubeVideos v
                         JOIN Podcasts p ON p.PodcastID = v.PodcastID
                         LEFT JOIN UserVideoHistory h ON h.VideoID = v.VideoID AND h.UserID = ?
                         WHERE p.UserID = ? AND p.PodcastID = ?
                     ) s
                     WHERE s.pos > 0
                       AND NOT EXISTS (SELECT 1 FROM GpodderSyncEpisodeActions a
                                       WHERE a.UserID = ? AND a.PodcastURL = ? AND a.EpisodeURL = s.url
                                         AND a.EpisodeID IS NULL AND a.Origin = 'pinepods' AND a.Timestamp >= s.ts)",
                )
                .bind(user_id)
                .bind(device)
                .bind(feed_url)
                .bind(prefix)
                .bind(suffix)
                .bind(user_id)
                .bind(user_id)
                .bind(podcast_id)
                .bind(user_id)
                .bind(feed_url)
                .execute(&mut *tx)
                .await?
                .rows_affected();
                tx.commit().await?;
                n
            },
        }))
    }
}
