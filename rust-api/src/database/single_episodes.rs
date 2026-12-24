//! Episodes a user added from a link that no podcast feed has. They live under one podcast row of
//! the user's own, `single://episodes`, that they don't subscribe to: it stays out of the library,
//! sync and refreshes, and goes away once none of its episodes is used.

use super::*;
use crate::services::episode_link::{SINGLE_EPISODES_FEED, SINGLE_EPISODES_NAME};

pub struct NewSingleEpisode {
    pub title: String,
    /// HTML, already escaped.
    pub description: String,
    pub audio_url: String,
    pub artwork_url: String,
    pub pub_date: chrono::DateTime<Utc>,
    pub duration: i32,
    pub is_video: bool,
}

impl DatabasePool {
    /// The user's "Single episodes" row, made on first use.
    async fn single_episodes_podcast(&self, user_id: i32) -> AppResult<i32> {
        if let Some(id) = self.podcast_row_for_feed(user_id, SINGLE_EPISODES_FEED).await? {
            self.mark_subscription_use(id, user_id, false, crate::services::sync::SyncOrigin::Pinepods).await?;
            return Ok(id);
        }
        let id = dialect_match!(self, {
            pg(pool) => {
                q::query_scalar(
                    r#"INSERT INTO "Podcasts"
                       (podcastname, artworkurl, author, categories, description, episodecount, feedurl, websiteurl,
                        explicit, userid, feedcutoffdays, podcastindexid, subscribed, unsubscribedsince)
                       VALUES ($1, '/static/assets/default-podcast.png', '', '{}', 'Episodes added from a link', 0, $2, '',
                               FALSE, $3, 0, 0, FALSE, CURRENT_TIMESTAMP)
                       RETURNING podcastid"#,
                )
                .bind(SINGLE_EPISODES_NAME)
                .bind(SINGLE_EPISODES_FEED)
                .bind(user_id)
                .fetch_one(pool)
                .await?
            },
            mysql(pool) => {
                sqlx::query(
                    "INSERT INTO Podcasts
                     (PodcastName, ArtworkURL, Author, Categories, Description, EpisodeCount, FeedURL, WebsiteURL,
                      Explicit, UserID, FeedCutoffDays, PodcastIndexID, Subscribed, UnsubscribedSince)
                     VALUES (?, '/static/assets/default-podcast.png', '', '{}', 'Episodes added from a link', 0, ?, '',
                             0, ?, 0, 0, 0, CURRENT_TIMESTAMP)",
                )
                .bind(SINGLE_EPISODES_NAME)
                .bind(SINGLE_EPISODES_FEED)
                .bind(user_id)
                .execute(pool)
                .await?
                .last_insert_id() as i32
            },
        });
        self.link_feed_or_warn(id).await;
        Ok(id)
    }

    /// Keep an episode that has no feed. The same address again is the same episode. Returns
    /// (episode, podcast).
    pub async fn add_single_episode(&self, user_id: i32, episode: &NewSingleEpisode) -> AppResult<(i32, i32)> {
        let podcast_id = self.single_episodes_podcast(user_id).await?;
        let feed_id = self.feed_of_podcast(podcast_id).await?;
        let text = crate::services::search_text::plain_text(&episode.description);
        let episode_id = dialect_match!(self, {
            pg(pool) => {
                let found: Option<i32> = q::query_scalar(r#"SELECT episodeid FROM "Episodes" WHERE feedid = $1 AND episodeurl = $2 LIMIT 1"#)
                    .bind(feed_id)
                    .bind(&episode.audio_url)
                    .fetch_optional(pool)
                    .await?;
                match found {
                    Some(id) => id,
                    None => {
                        q::query_scalar(
                            r#"INSERT INTO "Episodes"
                               (podcastid, feedid, episodetitle, episodedescription, episodeurl, episodeartwork, episodepubdate, episodeduration, is_video, descriptiontext)
                               VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
                               RETURNING episodeid"#,
                        )
                        .bind(podcast_id)
                        .bind(feed_id)
                        .bind(&episode.title)
                        .bind(&episode.description)
                        .bind(&episode.audio_url)
                        .bind(&episode.artwork_url)
                        .bind(episode.pub_date.naive_utc())
                        .bind(episode.duration)
                        .bind(episode.is_video)
                        .bind(&text)
                        .fetch_one(pool)
                        .await?
                    }
                }
            },
            mysql(pool) => {
                let found: Option<i32> = sqlx::query_scalar("SELECT EpisodeID FROM Episodes WHERE FeedID = ? AND EpisodeURL = ? LIMIT 1")
                    .bind(feed_id)
                    .bind(&episode.audio_url)
                    .fetch_optional(pool)
                    .await?;
                match found {
                    Some(id) => id,
                    None => {
                        sqlx::query(
                            "INSERT INTO Episodes
                             (PodcastID, FeedID, EpisodeTitle, EpisodeDescription, EpisodeURL, EpisodeArtwork, EpisodePubDate, EpisodeDuration, is_video, DescriptionText)
                             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                        )
                        .bind(podcast_id)
                        .bind(feed_id)
                        .bind(&episode.title)
                        .bind(&episode.description)
                        .bind(&episode.audio_url)
                        .bind(&episode.artwork_url)
                        .bind(episode.pub_date.naive_utc())
                        .bind(episode.duration)
                        .bind(episode.is_video)
                        .bind(&text)
                        .execute(pool)
                        .await?
                        .last_insert_id() as i32
                    }
                }
            },
        });
        Ok((episode_id, podcast_id))
    }

    /// The user's single episodes in the shape `parse_feed_episodes` gives a feed's.
    pub(super) async fn single_episodes_as_feed(&self, user_id: i32) -> AppResult<Vec<serde_json::Value>> {
        type Row = (Option<String>, Option<String>, Option<String>, Option<String>, Option<chrono::NaiveDateTime>, Option<i32>, Option<bool>);
        let rows: Vec<Row> = dialect_match!(self, {
            pg(pool) => {
                q::query_as(
                    r#"SELECT e.episodetitle, e.episodedescription, e.episodeurl, e.episodeartwork, e.episodepubdate, e.episodeduration, e.is_video
                       FROM "Episodes" e JOIN "Podcasts" p ON p.feedid = e.feedid
                       WHERE p.userid = $1 AND p.feedurl = $2 ORDER BY e.episodeid DESC"#,
                )
                .bind(user_id)
                .bind(SINGLE_EPISODES_FEED)
                .fetch_all(pool)
                .await?
            },
            mysql(pool) => {
                sqlx::query_as(
                    "SELECT e.EpisodeTitle, e.EpisodeDescription, e.EpisodeURL, e.EpisodeArtwork, CAST(e.EpisodePubDate AS DATETIME), e.EpisodeDuration, e.is_video
                     FROM Episodes e JOIN Podcasts p ON p.FeedID = e.FeedID
                     WHERE p.UserID = ? AND p.FeedURL = ? ORDER BY e.EpisodeID DESC",
                )
                .bind(user_id)
                .bind(SINGLE_EPISODES_FEED)
                .fetch_all(pool)
                .await?
            },
        });
        Ok(rows
            .into_iter()
            .map(|(title, description, url, artwork, date, duration, is_video)| {
                serde_json::json!({
                    "title": title,
                    "description": description,
                    "pub_date": date.map(|d| d.and_utc().to_rfc3339()),
                    "enclosure_url": url,
                    "enclosure_length": null,
                    "artwork": artwork,
                    "content": description,
                    "duration": duration,
                    "guid": url,
                    "is_video": is_video.unwrap_or(false),
                })
            })
            .collect())
    }
}
