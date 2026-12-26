//! Live streams and premieres of YouTube channels, until their recording can be added.

use super::*;

impl DatabasePool {
    /// Whether a channel podcast has streams waiting for their recording.
    pub async fn has_waiting_youtube_videos(&self, podcast_id: i32) -> AppResult<bool> {
        let found: Option<i32> = dialect_match!(self, {
            pg(pool) => {
                q::query_scalar(r#"SELECT w.feedid FROM "YouTubeWaitingVideos" w JOIN "Podcasts" p ON p.feedid = w.feedid
                                   WHERE p.podcastid = $1 LIMIT 1"#)
                    .bind(podcast_id)
                    .fetch_optional(pool)
                    .await?
            },
            mysql(pool) => {
                sqlx::query_scalar("SELECT w.FeedID FROM YouTubeWaitingVideos w JOIN Podcasts p ON p.FeedID = w.FeedID
                                    WHERE p.PodcastID = ? LIMIT 1")
                    .bind(podcast_id)
                    .fetch_optional(pool)
                    .await?
            },
        });
        Ok(found.is_some())
    }

    /// A channel's waiting videos, with when each was last seen live or upcoming (Unix seconds).
    pub async fn waiting_youtube_videos(&self, feed_id: i32) -> AppResult<HashMap<String, i64>> {
        let rows: Vec<(String, i64)> = dialect_match!(self, {
            pg(pool) => {
                q::query_as(r#"SELECT youtubevideoid, lastliveat FROM "YouTubeWaitingVideos" WHERE feedid = $1"#)
                    .bind(feed_id)
                    .fetch_all(pool)
                    .await?
            },
            mysql(pool) => {
                sqlx::query_as("SELECT YouTubeVideoID, LastLiveAt FROM YouTubeWaitingVideos WHERE FeedID = ?")
                    .bind(feed_id)
                    .fetch_all(pool)
                    .await?
            },
        });
        Ok(rows.into_iter().collect())
    }

    /// Remember the videos that are live or upcoming, and forget the settled ones.
    pub async fn update_waiting_youtube_videos(&self, feed_id: i32, live: &[&str], settled: &[&str], now: i64) -> AppResult<()> {
        for id in live {
            dialect_match!(self, {
                pg(pool) => {
                    q::query(r#"INSERT INTO "YouTubeWaitingVideos" (feedid, youtubevideoid, lastliveat) VALUES ($1, $2, $3)
                                ON CONFLICT (feedid, youtubevideoid) DO UPDATE SET lastliveat = EXCLUDED.lastliveat"#)
                        .bind(feed_id)
                        .bind(*id)
                        .bind(now)
                        .execute(pool)
                        .await?;
                },
                mysql(pool) => {
                    sqlx::query("INSERT INTO YouTubeWaitingVideos (FeedID, YouTubeVideoID, LastLiveAt) VALUES (?, ?, ?)
                                 ON DUPLICATE KEY UPDATE LastLiveAt = VALUES(LastLiveAt)")
                        .bind(feed_id)
                        .bind(*id)
                        .bind(now)
                        .execute(pool)
                        .await?;
                },
            });
        }
        for id in settled {
            dialect_match!(self, {
                pg(pool) => {
                    q::query(r#"DELETE FROM "YouTubeWaitingVideos" WHERE feedid = $1 AND youtubevideoid = $2"#)
                        .bind(feed_id)
                        .bind(*id)
                        .execute(pool)
                        .await?;
                },
                mysql(pool) => {
                    sqlx::query("DELETE FROM YouTubeWaitingVideos WHERE FeedID = ? AND YouTubeVideoID = ?")
                        .bind(feed_id)
                        .bind(*id)
                        .execute(pool)
                        .await?;
                },
            });
        }
        Ok(())
    }
}
