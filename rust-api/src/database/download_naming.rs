//! What names server downloads: the templates, the episode details they use, and the rows that
//! point at the files.

use std::collections::HashMap;
use std::path::Path;

use super::*;
use crate::services::download_metadata::EpisodeMetadata;
use crate::services::download_naming::EpisodeValues;

/// One user's download (or possible download) of an episode, with everything its name can use.
#[derive(Debug, Clone)]
pub struct NamingRow {
    pub values: EpisodeValues,
    pub feed_id: i32,
    /// The feed's own template, when an admin gave it one.
    pub template: Option<String>,
    /// The download: its row, file and audio fingerprint. Empty for a possible one.
    pub download_id: i32,
    pub location: String,
    pub fingerprint: Option<String>,
}

/// A podcast named differently from the rest.
#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct PodcastTemplate {
    pub feed_id: i32,
    pub podcast: String,
    pub artwork: Option<String>,
    pub template: String,
}

/// A file being renamed. `NewPath` may not exist yet, and `OldPath` may be gone already.
#[derive(Debug, Clone)]
pub struct StartedRename {
    pub id: i32,
    pub old: String,
    pub new: String,
}

/// Which episodes to read details of.
pub enum NamingScope {
    /// One episode, as a user follows it.
    Episode { user_id: i32, episode_id: i32 },
    /// Every download, except of podcasts made from the user's own files.
    Downloads,
    /// Episodes to show an admin what a template does with.
    Samples { user_id: i32, podcast_id: Option<i32>, pick: SamplePick },
}

#[derive(Clone, Copy)]
pub enum SamplePick {
    Recent,
    Longest,
    Numbered,
    Special,
}

macro_rules! naming_row {
    ($row:expr) => {{
        let r = $row;
        let text = |name: &str| r.try_get::<Option<String>, _>(name).map(Option::unwrap_or_default);
        NamingRow {
            values: EpisodeValues {
                episode_id: r.try_get("episode_id")?,
                podcast_id: r.try_get("feed_id")?,
                user_id: r.try_get("user_id")?,
                username: text("username")?,
                podcast: text("podcast")?,
                podcast_author: r.try_get("author")?,
                title: text("title")?,
                guid: r.try_get("guid")?,
                episode_type: r.try_get("kind")?,
                season: r.try_get("season")?,
                episode: r.try_get("number")?,
                track: None,
                duration: r.try_get("duration")?,
                published: r.try_get("published")?,
                downloaded: r.try_get::<Option<chrono::NaiveDateTime>, _>("downloaded")?.unwrap_or_else(|| Utc::now().naive_utc()),
            },
            feed_id: r.try_get("feed_id")?,
            template: r.try_get("template")?,
            download_id: r.try_get("download_id")?,
            location: text("location")?,
            fingerprint: r.try_get("fingerprint")?,
        }
    }};
}

impl DatabasePool {
    /// The admin's template; `None` for the default.
    pub async fn download_template(&self) -> AppResult<Option<String>> {
        let found: Option<Option<String>> = dialect_match!(self, {
            pg(pool) => q::query_scalar(r#"SELECT downloadpathtemplate FROM "AppSettings" LIMIT 1"#).fetch_optional(pool).await?,
            mysql(pool) => sqlx::query_scalar("SELECT DownloadPathTemplate FROM AppSettings LIMIT 1").fetch_optional(pool).await?,
        });
        Ok(found.flatten().filter(|t| !t.trim().is_empty()))
    }

    pub async fn set_download_template(&self, template: Option<&str>) -> AppResult<()> {
        dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "AppSettings" SET downloadpathtemplate = $1"#).bind(template).execute(pool).await?;
            },
            mysql(pool) => {
                sqlx::query("UPDATE AppSettings SET DownloadPathTemplate = ?").bind(template).execute(pool).await?;
            },
        });
        Ok(())
    }

    /// The podcasts with a template of their own. Named as `user_id` sees them, if they follow it.
    pub async fn podcast_download_templates(&self, user_id: i32) -> AppResult<Vec<PodcastTemplate>> {
        type Row = (i32, String, Option<String>, Option<String>, i32);
        let rows: Vec<Row> = dialect_match!(self, {
            pg(pool) => q::query_as(
                r#"SELECT f.feedid, f.downloadpathtemplate, p.podcastname, p.artworkurl, p.userid
                   FROM "Feeds" f JOIN "Podcasts" p ON p.feedid = f.feedid
                   WHERE f.downloadpathtemplate IS NOT NULL"#,
            )
            .fetch_all(pool)
            .await?,
            mysql(pool) => sqlx::query_as(
                "SELECT f.FeedID, f.DownloadPathTemplate, p.PodcastName, p.ArtworkURL, p.UserID
                 FROM Feeds f JOIN Podcasts p ON p.FeedID = f.FeedID
                 WHERE f.DownloadPathTemplate IS NOT NULL",
            )
            .fetch_all(pool)
            .await?,
        });
        let mut found: HashMap<i32, (bool, PodcastTemplate)> = HashMap::new();
        for (feed_id, template, name, artwork, owner) in rows {
            let entry = (owner == user_id, PodcastTemplate { feed_id, podcast: name.unwrap_or_default(), artwork, template });
            match found.get(&feed_id) {
                Some((own, _)) if *own || !entry.0 => {}
                _ => {
                    found.insert(feed_id, entry);
                }
            }
        }
        let mut list: Vec<PodcastTemplate> = found.into_values().map(|(_, t)| t).collect();
        list.sort_by_key(|t| (t.podcast.to_lowercase(), t.feed_id));
        Ok(list)
    }

    /// Give a feed a template of its own, or `None` to follow the server's. Returns whether the feed exists.
    pub async fn set_feed_download_template(&self, feed_id: i32, template: Option<&str>) -> AppResult<bool> {
        let exists: Option<i32> = dialect_match!(self, {
            pg(pool) => q::query_scalar(r#"SELECT feedid FROM "Feeds" WHERE feedid = $1"#).bind(feed_id).fetch_optional(pool).await?,
            mysql(pool) => sqlx::query_scalar("SELECT FeedID FROM Feeds WHERE FeedID = ?").bind(feed_id).fetch_optional(pool).await?,
        });
        dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "Feeds" SET downloadpathtemplate = $1 WHERE feedid = $2"#).bind(template).bind(feed_id).execute(pool).await?;
            },
            mysql(pool) => {
                sqlx::query("UPDATE Feeds SET DownloadPathTemplate = ? WHERE FeedID = ?").bind(template).bind(feed_id).execute(pool).await?;
            },
        });
        Ok(exists.is_some())
    }

    /// A podcast is moving from feed `old` to `new`: its template goes along, unless others follow
    /// `new` already.
    pub async fn carry_download_template(&self, old: i32, new: i32) -> AppResult<()> {
        dialect_match!(self, {
            pg(pool) => {
                q::query(
                    r#"UPDATE "Feeds" SET downloadpathtemplate = (SELECT o.downloadpathtemplate FROM "Feeds" o WHERE o.feedid = $1)
                       WHERE feedid = $2 AND downloadpathtemplate IS NULL
                         AND NOT EXISTS (SELECT 1 FROM "Podcasts" p WHERE p.feedid = $2)"#,
                )
                .bind(old)
                .bind(new)
                .execute(pool)
                .await?;
            },
            mysql(pool) => {
                sqlx::query(
                    "UPDATE Feeds n JOIN Feeds o ON o.FeedID = ? SET n.DownloadPathTemplate = o.DownloadPathTemplate
                     WHERE n.FeedID = ? AND n.DownloadPathTemplate IS NULL
                       AND NOT EXISTS (SELECT 1 FROM Podcasts p WHERE p.FeedID = n.FeedID)",
                )
                .bind(old)
                .bind(new)
                .execute(pool)
                .await?;
            },
        });
        Ok(())
    }

    /// The details names are made from. `track` isn't filled in; see [`DatabasePool::track_numbers`].
    pub async fn naming_rows(&self, scope: NamingScope) -> AppResult<Vec<NamingRow>> {
        const PG_COLUMNS: &str = r#"e.episodeid AS episode_id, p.feedid AS feed_id, p.userid AS user_id, u.username AS username,
            p.podcastname AS podcast, p.author AS author, e.episodetitle AS title, e.episodeguid AS guid,
            e.episodetype AS kind, e.seasonnumber AS season, e.episodenumber AS number,
            e.episodeduration AS duration, e.episodepubdate AS published, f.downloadpathtemplate AS template"#;
        const MY_COLUMNS: &str = "e.EpisodeID AS episode_id, p.FeedID AS feed_id, p.UserID AS user_id, u.Username AS username,
            p.PodcastName AS podcast, p.Author AS author, e.EpisodeTitle AS title, e.EpisodeGUID AS guid,
            e.EpisodeType AS kind, e.SeasonNumber AS season, e.EpisodeNumber AS number,
            e.EpisodeDuration AS duration, CAST(e.EpisodePubDate AS DATETIME) AS published, f.DownloadPathTemplate AS template";
        const PG_FROM: &str = r#""Episodes" e
            JOIN "Podcasts" p ON p.feedid = e.feedid
            JOIN "Users" u ON u.userid = p.userid
            LEFT JOIN "Feeds" f ON f.feedid = p.feedid"#;
        const MY_FROM: &str = "Episodes e
            JOIN Podcasts p ON p.FeedID = e.FeedID
            JOIN Users u ON u.UserID = p.UserID
            LEFT JOIN Feeds f ON f.FeedID = p.FeedID";
        const NO_DOWNLOAD_PG: &str = "NULL::timestamp AS downloaded, 0 AS download_id, NULL::text AS location, NULL::text AS fingerprint";
        const NO_DOWNLOAD_MY: &str = "CAST(NULL AS DATETIME) AS downloaded, CAST(0 AS SIGNED INTEGER) AS download_id, CAST(NULL AS CHAR) AS location, CAST(NULL AS CHAR) AS fingerprint";

        // SAFETY: only the fixed text here and integers are formatted in.
        let (pg, my) = match scope {
            NamingScope::Episode { user_id, episode_id } => (
                format!("SELECT {PG_COLUMNS}, {NO_DOWNLOAD_PG} FROM {PG_FROM} WHERE e.episodeid = {episode_id} AND p.userid = {user_id} LIMIT 1"),
                format!("SELECT {MY_COLUMNS}, {NO_DOWNLOAD_MY} FROM {MY_FROM} WHERE e.EpisodeID = {episode_id} AND p.UserID = {user_id} LIMIT 1"),
            ),
            NamingScope::Downloads => (
                format!(
                    r#"SELECT {PG_COLUMNS}, de.downloadeddate::timestamp AS downloaded, de.downloadid AS download_id,
                              de.downloadedlocation AS location, de.audiofingerprint AS fingerprint
                       FROM {PG_FROM}
                       JOIN "DownloadedEpisodes" de ON de.episodeid = e.episodeid AND de.userid = p.userid
                       WHERE p.feedurl NOT LIKE 'local://%' ORDER BY de.downloadid"#
                ),
                format!(
                    "SELECT {MY_COLUMNS}, CAST(de.DownloadedDate AS DATETIME) AS downloaded, de.DownloadID AS download_id,
                            de.DownloadedLocation AS location, de.AudioFingerprint AS fingerprint
                     FROM {MY_FROM}
                     JOIN DownloadedEpisodes de ON de.EpisodeID = e.EpisodeID AND de.UserID = p.UserID
                     WHERE p.FeedURL NOT LIKE 'local://%' ORDER BY de.DownloadID"
                ),
            ),
            NamingScope::Samples { user_id, podcast_id, pick } => {
                let podcast = |column: &str| podcast_id.map(|id| format!(" AND {column} = {id}")).unwrap_or_default();
                let (filter_pg, filter_my, order_pg, order_my, limit) = match pick {
                    SamplePick::Recent => ("", "", "e.episodepubdate DESC", "e.EpisodePubDate DESC", 200),
                    SamplePick::Longest => ("", "", "LENGTH(e.episodetitle) DESC", "CHAR_LENGTH(e.EpisodeTitle) DESC", 5),
                    SamplePick::Numbered => (" AND e.seasonnumber IS NOT NULL AND e.episodenumber IS NOT NULL", " AND e.SeasonNumber IS NOT NULL AND e.EpisodeNumber IS NOT NULL", "e.episodepubdate DESC", "e.EpisodePubDate DESC", 5),
                    SamplePick::Special => (" AND e.episodetype IN ('bonus', 'trailer')", " AND e.EpisodeType IN ('bonus', 'trailer')", "e.episodepubdate DESC", "e.EpisodePubDate DESC", 5),
                };
                (
                    format!(
                        "SELECT {PG_COLUMNS}, {NO_DOWNLOAD_PG} FROM {PG_FROM}
                         WHERE p.userid = {user_id} AND p.feedurl NOT LIKE 'local://%' AND e.episodepubdate IS NOT NULL{filter_pg}{}
                         ORDER BY {order_pg}, e.episodeid DESC LIMIT {limit}",
                        podcast("p.podcastid")
                    ),
                    format!(
                        "SELECT {MY_COLUMNS}, {NO_DOWNLOAD_MY} FROM {MY_FROM}
                         WHERE p.UserID = {user_id} AND p.FeedURL NOT LIKE 'local://%' AND e.EpisodePubDate IS NOT NULL{filter_my}{}
                         ORDER BY {order_my}, e.EpisodeID DESC LIMIT {limit}",
                        podcast("p.PodcastID")
                    ),
                )
            }
        };
        let mut found = Vec::new();
        dialect_match!(self, {
            pg(pool) => {
                for row in &q::query(sqlx::AssertSqlSafe(pg)).fetch_all(pool).await? {
                    found.push(naming_row!(row));
                }
            },
            mysql(pool) => {
                for row in &sqlx::query(sqlx::AssertSqlSafe(my)).fetch_all(pool).await? {
                    found.push(naming_row!(row));
                }
            },
        });
        Ok(found)
    }

    /// Each episode's place in its feed, by episode ID: 1 for the oldest, counting every episode
    /// PinePods knows, numbered by the show or not. Episodes published at the same moment go by the
    /// show's own numbers, then in the order the feed listed them (newest first).
    pub async fn track_numbers(&self, feed_id: i32) -> AppResult<HashMap<i32, i32>> {
        type Row = (i32, Option<chrono::NaiveDateTime>, Option<i32>, Option<i32>);
        let mut rows: Vec<Row> = dialect_match!(self, {
            pg(pool) => q::query_as(r#"SELECT episodeid, episodepubdate, seasonnumber, episodenumber FROM "Episodes" WHERE feedid = $1"#)
                .bind(feed_id)
                .fetch_all(pool)
                .await?,
            mysql(pool) => sqlx::query_as("SELECT EpisodeID, CAST(EpisodePubDate AS DATETIME), SeasonNumber, EpisodeNumber FROM Episodes WHERE FeedID = ?")
                .bind(feed_id)
                .fetch_all(pool)
                .await?,
        });
        rows.sort_by_key(|(id, published, season, number)| {
            (*published, season.unwrap_or(0), number.unwrap_or(0), std::cmp::Reverse(*id))
        });
        Ok(rows.into_iter().zip(1..).map(|((id, ..), track)| (id, track)).collect())
    }

    /// The track number to put in an episode's file; `None` when that's turned off.
    pub async fn track_to_embed(&self, episode_id: i32) -> AppResult<Option<u32>> {
        if !self.get_download_settings().await?.track_numbers {
            return Ok(None);
        }
        let feed: Option<Option<i32>> = dialect_match!(self, {
            pg(pool) => q::query_scalar(r#"SELECT feedid FROM "Episodes" WHERE episodeid = $1"#).bind(episode_id).fetch_optional(pool).await?,
            mysql(pool) => sqlx::query_scalar("SELECT FeedID FROM Episodes WHERE EpisodeID = ?").bind(episode_id).fetch_optional(pool).await?,
        });
        let Some(feed) = feed.flatten() else { return Ok(None) };
        Ok(self.track_numbers(feed).await?.get(&episode_id).map(|t| *t as u32))
    }

    /// What goes into an episode's file, and the metadata files beside it.
    pub async fn episode_metadata(&self, user_id: i32, episode_id: i32) -> AppResult<EpisodeMetadata> {
        macro_rules! metadata {
            ($row:expr) => {{
                let r = $row;
                EpisodeMetadata {
                    title: r.try_get("title")?,
                    artist: r.try_get::<Option<String>, _>("author")?.unwrap_or_else(|| "Unknown".to_string()),
                    album: r.try_get("podcast")?,
                    date: r.try_get("published")?,
                    description: r.try_get("description")?,
                    feed_url: r.try_get("feed_url")?,
                    episode_url: r.try_get("url")?,
                    guid: r.try_get("guid")?,
                    duration: r.try_get("duration")?,
                    episode_artwork: r.try_get("artwork")?,
                    podcast_artwork: r.try_get("podcast_artwork")?,
                    track: None,
                }
            }};
        }
        let mut meta = dialect_match!(self, {
            pg(pool) => {
                let row = q::query(
                    r#"SELECT e.episodetitle AS title, p.author AS author, p.podcastname AS podcast, e.episodepubdate AS published,
                              e.episodedescription AS description, p.feedurl AS feed_url, e.episodeurl AS url, e.episodeguid AS guid,
                              e.episodeduration AS duration, e.episodeartwork AS artwork, p.artworkurl AS podcast_artwork
                       FROM "Episodes" e JOIN "Podcasts" p ON p.feedid = e.feedid AND p.userid = $2
                       WHERE e.episodeid = $1 LIMIT 1"#,
                )
                .bind(episode_id)
                .bind(user_id)
                .fetch_one(pool)
                .await?;
                metadata!(row)
            },
            mysql(pool) => {
                let row = sqlx::query(
                    "SELECT e.EpisodeTitle AS title, p.Author AS author, p.PodcastName AS podcast, CAST(e.EpisodePubDate AS DATETIME) AS published,
                            e.EpisodeDescription AS description, p.FeedURL AS feed_url, e.EpisodeURL AS url, e.EpisodeGUID AS guid,
                            e.EpisodeDuration AS duration, e.EpisodeArtwork AS artwork, p.ArtworkURL AS podcast_artwork
                     FROM Episodes e JOIN Podcasts p ON p.FeedID = e.FeedID AND p.UserID = ?
                     WHERE e.EpisodeID = ? LIMIT 1",
                )
                .bind(user_id)
                .bind(episode_id)
                .fetch_one(pool)
                .await?;
                metadata!(row)
            },
        });
        meta.track = self.track_to_embed(episode_id).await?;
        Ok(meta)
    }

    /// Whose downloads a file is: `(user, episode)`. MySQL compares text without case and accents,
    /// which files have.
    pub async fn downloads_at(&self, path: &Path) -> AppResult<Vec<(i32, i32)>> {
        let path = path.to_string_lossy();
        Ok(dialect_match!(self, {
            pg(pool) => q::query_as(r#"SELECT userid, episodeid FROM "DownloadedEpisodes" WHERE downloadedlocation = $1"#)
                .bind(path.as_ref())
                .fetch_all(pool)
                .await?,
            mysql(pool) => sqlx::query_as("SELECT UserID, EpisodeID FROM DownloadedEpisodes WHERE BINARY DownloadedLocation = BINARY ?")
                .bind(path.as_ref())
                .fetch_all(pool)
                .await?,
        }))
    }

    /// Record a finished download and count it, together.
    pub async fn record_download(&self, user_id: i32, episode_id: i32, size: i64, path: &Path, auto: bool) -> AppResult<()> {
        let path = path.to_string_lossy();
        dialect_match!(self, {
            pg(pool) => {
                let mut tx = q::begin(pool).await?;
                q::query(
                    r#"INSERT INTO "DownloadedEpisodes" (userid, episodeid, downloadedsize, downloadedlocation, autodownloaded)
                       VALUES ($1, $2, $3, $4, $5)"#,
                )
                .bind(user_id)
                .bind(episode_id)
                .bind(size)
                .bind(path.as_ref())
                .bind(auto)
                .execute(&mut *tx)
                .await?;
                q::query(r#"UPDATE "UserStats" SET episodesdownloaded = episodesdownloaded + 1 WHERE userid = $1"#)
                    .bind(user_id)
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await?;
            },
            mysql(pool) => {
                let mut tx = pool.begin().await?;
                sqlx::query(
                    "INSERT INTO DownloadedEpisodes (UserID, EpisodeID, DownloadedSize, DownloadedLocation, AutoDownloaded)
                     VALUES (?, ?, ?, ?, ?)",
                )
                .bind(user_id)
                .bind(episode_id)
                .bind(size)
                .bind(path.as_ref())
                .bind(auto)
                .execute(&mut *tx)
                .await?;
                sqlx::query("UPDATE UserStats SET EpisodesDownloaded = EpisodesDownloaded + 1 WHERE UserID = ?")
                    .bind(user_id)
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await?;
            },
        });
        Ok(())
    }

    /// Where a download is now; `None` once it's gone.
    pub async fn download_location(&self, download_id: i32) -> AppResult<Option<String>> {
        let found: Option<Option<String>> = dialect_match!(self, {
            pg(pool) => q::query_scalar(r#"SELECT downloadedlocation FROM "DownloadedEpisodes" WHERE downloadid = $1"#)
                .bind(download_id)
                .fetch_optional(pool)
                .await?,
            mysql(pool) => sqlx::query_scalar("SELECT DownloadedLocation FROM DownloadedEpisodes WHERE DownloadID = ?")
                .bind(download_id)
                .fetch_optional(pool)
                .await?,
        });
        Ok(found.flatten())
    }

    pub async fn set_download_location(&self, download_id: i32, path: &Path) -> AppResult<()> {
        let path = path.to_string_lossy();
        dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "DownloadedEpisodes" SET downloadedlocation = $1 WHERE downloadid = $2"#)
                    .bind(path.as_ref())
                    .bind(download_id)
                    .execute(pool)
                    .await?;
            },
            mysql(pool) => {
                sqlx::query("UPDATE DownloadedEpisodes SET DownloadedLocation = ? WHERE DownloadID = ?")
                    .bind(path.as_ref())
                    .bind(download_id)
                    .execute(pool)
                    .await?;
            },
        });
        Ok(())
    }

    /// Point every download of the file `old` at `new`.
    pub async fn move_download_locations(&self, old: &str, new: &str) -> AppResult<()> {
        dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "DownloadedEpisodes" SET downloadedlocation = $1 WHERE downloadedlocation = $2"#)
                    .bind(new)
                    .bind(old)
                    .execute(pool)
                    .await?;
            },
            mysql(pool) => {
                sqlx::query("UPDATE DownloadedEpisodes SET DownloadedLocation = ? WHERE BINARY DownloadedLocation = BINARY ?")
                    .bind(new)
                    .bind(old)
                    .execute(pool)
                    .await?;
            },
        });
        Ok(())
    }

    pub async fn start_download_rename(&self, old: &Path, new: &Path) -> AppResult<i32> {
        let (old, new) = (old.to_string_lossy(), new.to_string_lossy());
        Ok(dialect_match!(self, {
            pg(pool) => q::query_scalar(r#"INSERT INTO "DownloadRenames" (oldpath, newpath) VALUES ($1, $2) RETURNING renameid"#)
                .bind(old.as_ref())
                .bind(new.as_ref())
                .fetch_one(pool)
                .await?,
            mysql(pool) => sqlx::query("INSERT INTO DownloadRenames (OldPath, NewPath) VALUES (?, ?)")
                .bind(old.as_ref())
                .bind(new.as_ref())
                .execute(pool)
                .await?
                .last_insert_id() as i32,
        }))
    }

    pub async fn end_download_rename(&self, id: i32) -> AppResult<()> {
        dialect_match!(self, {
            pg(pool) => {
                q::query(r#"DELETE FROM "DownloadRenames" WHERE renameid = $1"#).bind(id).execute(pool).await?;
            },
            mysql(pool) => {
                sqlx::query("DELETE FROM DownloadRenames WHERE RenameID = ?").bind(id).execute(pool).await?;
            },
        });
        Ok(())
    }

    pub async fn started_download_renames(&self) -> AppResult<Vec<StartedRename>> {
        let rows: Vec<(i32, String, String)> = dialect_match!(self, {
            pg(pool) => q::query_as(r#"SELECT renameid, oldpath, newpath FROM "DownloadRenames" ORDER BY renameid"#).fetch_all(pool).await?,
            mysql(pool) => sqlx::query_as("SELECT RenameID, OldPath, NewPath FROM DownloadRenames ORDER BY RenameID").fetch_all(pool).await?,
        });
        Ok(rows.into_iter().map(|(id, old, new)| StartedRename { id, old, new }).collect())
    }

    /// Whether an AI job may be about to read the episode's file.
    pub async fn episode_is_being_transcribed(&self, episode_id: i32) -> AppResult<bool> {
        let n: i64 = dialect_match!(self, {
            pg(pool) => q::query_scalar(r#"SELECT COUNT(*) FROM "EpisodeTranscripts" WHERE episodeid = $1 AND status IN ('running', 'pending')"#)
                .bind(episode_id)
                .fetch_one(pool)
                .await?,
            mysql(pool) => sqlx::query_scalar("SELECT COUNT(*) FROM EpisodeTranscripts WHERE EpisodeID = ? AND Status IN ('running', 'pending')")
                .bind(episode_id)
                .fetch_one(pool)
                .await?,
        });
        Ok(n > 0)
    }

    /// Remove a user's download of an episode: its row, then its file unless another download uses
    /// it. Returns whether there was one.
    pub async fn remove_episode_download(&self, user_id: i32, episode_id: i32) -> AppResult<bool> {
        let _files = crate::services::download_files::lock().await;
        let path = self.get_download_location(episode_id, user_id).await.ok().flatten();
        let deleted = self.delete_episode(user_id, episode_id, false).await?;
        self.remove_download_file(path.as_deref()).await;
        Ok(deleted)
    }
}
