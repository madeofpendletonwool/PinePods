//! Server-side downloads and auto-delete.

use super::*;

/// Condition that "delete when finished" removes download `de` of podcast `p` and user `u` once
/// its episode was completed at `completed_at`, after the hour's grace.
fn deleted_when_finished(mysql: bool, completed_at: &str) -> String {
    let enabled = if mysql {
        "COALESCE(p.AutoDeleteOnComplete, u.AutoDeleteOnComplete, 0) = 1"
    } else {
        "COALESCE(p.autodeleteoncomplete, u.autodeleteoncomplete, FALSE)"
    };
    format!(
        "{enabled} AND p.FeedURL NOT LIKE 'local://%'
         AND ({completed_at} IS NULL OR {completed_at} >= de.DownloadedDate)"
    )
}

impl DatabasePool {
    // Get downloaded episodes - matches Python download_episode_list function
    pub async fn download_episode_list(&self, user_id: i32) -> AppResult<Vec<crate::handlers::podcasts::DownloadedEpisode>> {
        dialect_match!(self, {
            pg(pool) => {
                let rows = q::query(
                    r#"SELECT * FROM (
                        SELECT
                            "Podcasts".podcastid as podcastid,
                            "Podcasts".podcastname as podcastname,
                            "Podcasts".artworkurl as artworkurl,
                            "Episodes".episodeid as episodeid,
                            "Episodes".episodetitle as episodetitle,
                            "Episodes".episodepubdate as episodepubdate,
                            "Episodes".episodedescription as episodedescription,
                            CASE 
                                WHEN "Podcasts".usepodcastcoverscustomized = TRUE AND "Podcasts".usepodcastcovers = TRUE THEN "Podcasts".artworkurl
                                WHEN "Users".usepodcastcovers = TRUE THEN "Podcasts".artworkurl
                                ELSE "Episodes".episodeartwork
                            END as episodeartwork,
                            "Episodes".episodeurl as episodeurl,
                            "Episodes".episodeduration as episodeduration,
                            "Podcasts".podcastindexid as podcastindexid,
                            "Podcasts".websiteurl as websiteurl,
                            "DownloadedEpisodes".downloadedlocation as downloadedlocation,
                            "UserEpisodeHistory".listenduration as listenduration,
                            COALESCE((SELECT ues.completed FROM "UserEpisodeState" ues WHERE ues.episodeid = "Episodes".episodeid AND ues.userid = "Podcasts".userid), FALSE) as completed,
                            CASE WHEN "SavedEpisodes".episodeid IS NOT NULL THEN TRUE ELSE FALSE END AS saved,
                            CASE WHEN "EpisodeQueue".episodeid IS NOT NULL THEN TRUE ELSE FALSE END AS queued,
                            TRUE as downloaded,
                            FALSE as is_youtube,
                            "Episodes".is_video as is_video
                        FROM "DownloadedEpisodes"
                        INNER JOIN "Episodes" ON "DownloadedEpisodes".episodeid = "Episodes".episodeid
                        INNER JOIN "Podcasts" ON "Episodes".feedid = "Podcasts".feedid AND "Podcasts".userid = "DownloadedEpisodes".userid
                        LEFT JOIN "Users" ON "Podcasts".userid = "Users".userid
                        LEFT JOIN "UserEpisodeHistory" ON
                            "DownloadedEpisodes".episodeid = "UserEpisodeHistory".episodeid
                            AND "DownloadedEpisodes".userid = "UserEpisodeHistory".userid
                        LEFT JOIN "SavedEpisodes" ON
                            "DownloadedEpisodes".episodeid = "SavedEpisodes".episodeid
                            AND "SavedEpisodes".userid = $1
                        LEFT JOIN "EpisodeQueue" ON
                            "DownloadedEpisodes".episodeid = "EpisodeQueue".episodeid
                            AND "EpisodeQueue".userid = $2
                            AND "EpisodeQueue".is_youtube = FALSE
                        WHERE "DownloadedEpisodes".userid = $3

                        UNION ALL

                        SELECT
                            "Podcasts".podcastid as podcastid,
                            "Podcasts".podcastname as podcastname,
                            "Podcasts".artworkurl as artworkurl,
                            "YouTubeVideos".videoid as episodeid,
                            "YouTubeVideos".videotitle as episodetitle,
                            "YouTubeVideos".publishedat as episodepubdate,
                            "YouTubeVideos".videodescription as episodedescription,
                            CASE 
                                WHEN "Podcasts".usepodcastcoverscustomized = TRUE AND "Podcasts".usepodcastcovers = TRUE THEN "Podcasts".artworkurl
                                WHEN "Users".usepodcastcovers = TRUE THEN "Podcasts".artworkurl
                                ELSE "YouTubeVideos".thumbnailurl
                            END as episodeartwork,
                            "YouTubeVideos".videourl as episodeurl,
                            "YouTubeVideos".duration as episodeduration,
                            "Podcasts".podcastindexid as podcastindexid,
                            "Podcasts".websiteurl as websiteurl,
                            "DownloadedVideos".downloadedlocation as downloadedlocation,
                            "YouTubeVideos".listenposition as listenduration,
                            "YouTubeVideos".completed as completed,
                            CASE WHEN "SavedVideos".videoid IS NOT NULL THEN TRUE ELSE FALSE END AS saved,
                            CASE WHEN "EpisodeQueue".episodeid IS NOT NULL AND "EpisodeQueue".is_youtube = TRUE THEN TRUE ELSE FALSE END AS queued,
                            TRUE as downloaded,
                            TRUE as is_youtube,
                            TRUE as is_video
                        FROM "DownloadedVideos"
                        INNER JOIN "YouTubeVideos" ON "DownloadedVideos".videoid = "YouTubeVideos".videoid
                        INNER JOIN "Podcasts" ON "YouTubeVideos".podcastid = "Podcasts".podcastid
                        LEFT JOIN "Users" ON "Podcasts".userid = "Users".userid
                        LEFT JOIN "SavedVideos" ON
                            "DownloadedVideos".videoid = "SavedVideos".videoid
                            AND "SavedVideos".userid = $4
                        LEFT JOIN "EpisodeQueue" ON
                            "DownloadedVideos".videoid = "EpisodeQueue".episodeid
                            AND "EpisodeQueue".userid = $5
                            AND "EpisodeQueue".is_youtube = TRUE
                        WHERE "DownloadedVideos".userid = $6
                    ) combined
                    ORDER BY episodepubdate DESC"#
                )
                .bind(user_id)
                .bind(user_id)
                .bind(user_id)
                .bind(user_id)
                .bind(user_id)
                .bind(user_id)
                .fetch_all(pool)
                .await?;
                
                let mut episodes = Vec::new();
                for row in rows {
                    episodes.push(crate::handlers::podcasts::DownloadedEpisode {
                        podcastid: row.try_get("podcastid")?,
                        podcastname: row.try_get("podcastname")?,
                        artworkurl: row.try_get("artworkurl").ok(),
                        episodeid: row.try_get("episodeid")?,
                        episodetitle: row.try_get("episodetitle")?,
                        episodepubdate: {
                            let naive = row.try_get::<chrono::NaiveDateTime, _>("episodepubdate")?;
                            naive.format("%Y-%m-%dT%H:%M:%S").to_string()
                        },
                        episodedescription: row.try_get("episodedescription")?,
                        episodeartwork: row.try_get("episodeartwork").ok(),
                        episodeurl: row.try_get("episodeurl")?,
                        episodeduration: row.try_get("episodeduration")?,
                        podcastindexid: row.try_get("podcastindexid").ok(),
                        websiteurl: row.try_get("websiteurl").ok(),
                        downloadedlocation: row.try_get("downloadedlocation")?,
                        listenduration: row.try_get("listenduration").ok(),
                        completed: row.try_get("completed")?,
                        saved: row.try_get("saved")?,
                        queued: row.try_get("queued")?,
                        downloaded: row.try_get("downloaded")?,
                        is_youtube: row.try_get("is_youtube")?,
                        is_video: row.try_get("is_video")?,
                    });
                }
                Ok(episodes)
            },
            mysql(pool) => {
                let rows = sqlx::query(
                    "SELECT * FROM (
                        SELECT
                            Podcasts.PodcastID as podcastid,
                            Podcasts.PodcastName as podcastname,
                            Podcasts.ArtworkURL as artworkurl,
                            Episodes.EpisodeID as episodeid,
                            Episodes.EpisodeTitle as episodetitle,
                            Episodes.EpisodePubDate as episodepubdate,
                            Episodes.EpisodeDescription as episodedescription,
                            CASE 
                                WHEN Podcasts.UsePodcastCoversCustomized = 1 AND Podcasts.UsePodcastCovers = 1 THEN Podcasts.ArtworkURL
                                WHEN Users.UsePodcastCovers = 1 THEN Podcasts.ArtworkURL
                                ELSE Episodes.EpisodeArtwork
                            END as episodeartwork,
                            Episodes.EpisodeURL as episodeurl,
                            Episodes.EpisodeDuration as episodeduration,
                            Podcasts.PodcastIndexID as podcastindexid,
                            Podcasts.WebsiteURL as websiteurl,
                            DownloadedEpisodes.DownloadedLocation as downloadedlocation,
                            UserEpisodeHistory.ListenDuration as listenduration,
                            COALESCE((SELECT ues.Completed FROM UserEpisodeState ues WHERE ues.EpisodeID = Episodes.EpisodeID AND ues.UserID = Podcasts.UserID), 0) as completed,
                            CASE WHEN SavedEpisodes.EpisodeID IS NOT NULL THEN TRUE ELSE FALSE END AS saved,
                            CASE WHEN EpisodeQueue.EpisodeID IS NOT NULL THEN TRUE ELSE FALSE END AS queued,
                            TRUE as downloaded,
                            FALSE as is_youtube,
                            Episodes.IsVideo as is_video
                        FROM DownloadedEpisodes
                        INNER JOIN Episodes ON DownloadedEpisodes.EpisodeID = Episodes.EpisodeID
                        INNER JOIN Podcasts ON Episodes.FeedID = Podcasts.FeedID AND Podcasts.UserID = DownloadedEpisodes.UserID
                        LEFT JOIN Users ON Podcasts.UserID = Users.UserID
                        LEFT JOIN UserEpisodeHistory ON
                            DownloadedEpisodes.EpisodeID = UserEpisodeHistory.EpisodeID
                            AND DownloadedEpisodes.UserID = UserEpisodeHistory.UserID
                        LEFT JOIN SavedEpisodes ON
                            DownloadedEpisodes.EpisodeID = SavedEpisodes.EpisodeID
                            AND SavedEpisodes.UserID = ?
                        LEFT JOIN EpisodeQueue ON
                            DownloadedEpisodes.EpisodeID = EpisodeQueue.EpisodeID
                            AND EpisodeQueue.UserID = ?
                            AND EpisodeQueue.is_youtube = FALSE
                        WHERE DownloadedEpisodes.UserID = ?

                        UNION ALL

                        SELECT
                            Podcasts.PodcastID as podcastid,
                            Podcasts.PodcastName as podcastname,
                            Podcasts.ArtworkURL as artworkurl,
                            YouTubeVideos.VideoID as episodeid,
                            YouTubeVideos.VideoTitle as episodetitle,
                            YouTubeVideos.PublishedAt as episodepubdate,
                            YouTubeVideos.VideoDescription as episodedescription,
                            CASE 
                                WHEN Podcasts.UsePodcastCoversCustomized = 1 AND Podcasts.UsePodcastCovers = 1 THEN Podcasts.ArtworkURL
                                WHEN Users.UsePodcastCovers = 1 THEN Podcasts.ArtworkURL
                                ELSE YouTubeVideos.ThumbnailURL
                            END as episodeartwork,
                            YouTubeVideos.VideoURL as episodeurl,
                            YouTubeVideos.Duration as episodeduration,
                            Podcasts.PodcastIndexID as podcastindexid,
                            Podcasts.WebsiteURL as websiteurl,
                            DownloadedVideos.DownloadedLocation as downloadedlocation,
                            YouTubeVideos.ListenPosition as listenduration,
                            YouTubeVideos.Completed as completed,
                            CASE WHEN SavedVideos.VideoID IS NOT NULL THEN TRUE ELSE FALSE END AS saved,
                            CASE WHEN EpisodeQueue.EpisodeID IS NOT NULL AND EpisodeQueue.is_youtube = TRUE THEN TRUE ELSE FALSE END AS queued,
                            TRUE as downloaded,
                            TRUE as is_youtube,
                            TRUE as is_video
                        FROM DownloadedVideos
                        INNER JOIN YouTubeVideos ON DownloadedVideos.VideoID = YouTubeVideos.VideoID
                        INNER JOIN Podcasts ON YouTubeVideos.PodcastID = Podcasts.PodcastID
                        LEFT JOIN Users ON Podcasts.UserID = Users.UserID
                        LEFT JOIN SavedVideos ON
                            DownloadedVideos.VideoID = SavedVideos.VideoID
                            AND SavedVideos.UserID = ?
                        LEFT JOIN EpisodeQueue ON
                            DownloadedVideos.VideoID = EpisodeQueue.EpisodeID
                            AND EpisodeQueue.UserID = ?
                            AND EpisodeQueue.is_youtube = TRUE
                        WHERE DownloadedVideos.UserID = ?
                    ) combined
                    ORDER BY episodepubdate DESC"
                )
                .bind(user_id)
                .bind(user_id)
                .bind(user_id)
                .bind(user_id)
                .bind(user_id)
                .bind(user_id)
                .fetch_all(pool)
                .await?;
                
                let mut episodes = Vec::new();
                for row in rows {
                    episodes.push(crate::handlers::podcasts::DownloadedEpisode {
                        podcastid: row.try_get("podcastid")?,
                        podcastname: row.try_get("podcastname")?,
                        artworkurl: row.try_get("artworkurl").ok(),
                        episodeid: row.try_get("episodeid")?,
                        episodetitle: row.try_get("episodetitle")?,
                        episodepubdate: {
                            let naive = row.try_get::<chrono::NaiveDateTime, _>("episodepubdate")?;
                            naive.format("%Y-%m-%dT%H:%M:%S").to_string()
                        },
                        episodedescription: row.try_get("episodedescription")?,
                        episodeartwork: row.try_get("episodeartwork").ok(),
                        episodeurl: row.try_get("episodeurl")?,
                        episodeduration: row.try_get("episodeduration")?,
                        podcastindexid: row.try_get("podcastindexid").ok(),
                        websiteurl: row.try_get("websiteurl").ok(),
                        downloadedlocation: row.try_get("downloadedlocation")?,
                        listenduration: row.try_get("listenduration").ok(),
                        completed: row.try_get("completed")?,
                        saved: row.try_get("saved")?,
                        queued: row.try_get("queued")?,
                        downloaded: row.try_get("downloaded")?,
                        is_youtube: row.try_get("is_youtube")?,
                        is_video: row.try_get("is_video")?,
                    });
                }
                Ok(episodes)
            },
        })
    }

    pub async fn get_podcast_download_summary(
        &self,
        user_id: i32,
        search: &str,
        filter: &str,
    ) -> AppResult<Vec<crate::handlers::podcasts::PodcastDownloadSummary>> {
        // Same search/filter as the paged query, so the podcast list and its counts match
        // what the episode list shows.
        let terms = download_search_terms(search);
        dialect_match!(self, {
            pg(pool) => {
                // Terms are bound from $2 and shared by both UNION branches.
                let ep_search = pg_term_clauses("e.episodetitle", "ep.podcastname", 2, terms.len());
                let yt_search = pg_term_clauses("yv.videotitle", "yp.podcastname", 2, terms.len());
                let ep_open = "NOT EXISTS (SELECT 1 FROM \"UserEpisodeState\" ues WHERE ues.episodeid = e.episodeid AND ues.userid = de.userid AND (ues.completed = TRUE OR ues.hidden = TRUE))";
                let ep_done = "COALESCE((SELECT ues.completed FROM \"UserEpisodeState\" ues WHERE ues.episodeid = e.episodeid AND ues.userid = de.userid), FALSE)";
                let ep_filter = match filter {
                    "completed"   => format!(" AND {ep_done} = TRUE"),
                    "in_progress" => format!(" AND {ep_open} AND ueh.listenduration IS NOT NULL AND ueh.listenduration > 0"),
                    "unplayed"    => format!(" AND {ep_open} AND COALESCE(ueh.listenduration, 0) = 0"),
                    _             => String::new(),
                };
                let yt_filter = match filter {
                    "completed"   => " AND yv.completed = TRUE",
                    "in_progress" => " AND yv.completed = FALSE AND yv.hidden = FALSE AND yv.listenposition IS NOT NULL AND yv.listenposition > 0",
                    "unplayed"    => " AND yv.completed = FALSE AND yv.hidden = FALSE AND COALESCE(yv.listenposition, 0) = 0",
                    _             => "",
                };
                let sql = format!(
                    r#"SELECT
                        p.podcastid,
                        p.podcastname,
                        p.artworkurl,
                        COUNT(*) AS episode_count,
                        COALESCE(SUM(downloads.size), 0)::bigint AS total_size
                    FROM (
                        SELECT ep.podcastid, de.downloadedsize AS size
                        FROM "DownloadedEpisodes" de
                        INNER JOIN "Episodes" e ON de.episodeid = e.episodeid
                        INNER JOIN "Podcasts" ep ON e.feedid = ep.feedid AND ep.userid = de.userid
                        LEFT JOIN "UserEpisodeHistory" ueh ON de.episodeid = ueh.episodeid AND de.userid = ueh.userid
                        WHERE de.userid = $1{ep_search}{ep_filter}

                        UNION ALL

                        SELECT yv.podcastid, dv.downloadedsize AS size
                        FROM "DownloadedVideos" dv
                        INNER JOIN "YouTubeVideos" yv ON dv.videoid = yv.videoid
                        INNER JOIN "Podcasts" yp ON yv.podcastid = yp.podcastid
                        WHERE dv.userid = $1{yt_search}{yt_filter}
                    ) downloads
                    INNER JOIN "Podcasts" p ON downloads.podcastid = p.podcastid
                    GROUP BY p.podcastid, p.podcastname, p.artworkurl
                    ORDER BY p.podcastname ASC"#,
                );

                // SAFETY: sql is built from static literals and numbered placeholders; search
                // terms are bound, never interpolated.
                let mut q = q::query(sqlx::AssertSqlSafe(sql.as_str())).bind(user_id);
                for t in &terms {
                    q = q.bind(t.clone());
                }
                let rows = q.fetch_all(pool).await?;

                let mut summaries = Vec::new();
                for row in rows {
                    summaries.push(crate::handlers::podcasts::PodcastDownloadSummary {
                        podcastid: row.try_get("podcastid")?,
                        podcastname: row.try_get("podcastname")?,
                        artworkurl: row.try_get("artworkurl").ok(),
                        episode_count: row.try_get("episode_count")?,
                        total_size: row.try_get("total_size").unwrap_or(0),
                    });
                }
                Ok(summaries)
            },
            mysql(pool) => {
                // `?` can't be reused: each branch binds user id, then every term twice.
                let ep_search = mysql_term_clauses("Episodes.EpisodeTitle", "ep.PodcastName", terms.len());
                let yt_search = mysql_term_clauses("YouTubeVideos.VideoTitle", "yp.PodcastName", terms.len());
                let ep_open = "NOT EXISTS (SELECT 1 FROM UserEpisodeState ues WHERE ues.EpisodeID = Episodes.EpisodeID AND ues.UserID = DownloadedEpisodes.UserID AND (ues.Completed = 1 OR ues.Hidden = 1))";
                let ep_done = "COALESCE((SELECT ues.Completed FROM UserEpisodeState ues WHERE ues.EpisodeID = Episodes.EpisodeID AND ues.UserID = DownloadedEpisodes.UserID), 0)";
                let ep_filter = match filter {
                    "completed"   => format!(" AND {ep_done} = 1"),
                    "in_progress" => format!(" AND {ep_open} AND UserEpisodeHistory.ListenDuration IS NOT NULL AND UserEpisodeHistory.ListenDuration > 0"),
                    "unplayed"    => format!(" AND {ep_open} AND COALESCE(UserEpisodeHistory.ListenDuration, 0) = 0"),
                    _             => String::new(),
                };
                let yt_filter = match filter {
                    "completed"   => " AND YouTubeVideos.Completed = 1",
                    "in_progress" => " AND YouTubeVideos.Completed = 0 AND YouTubeVideos.Hidden = 0 AND YouTubeVideos.ListenPosition IS NOT NULL AND YouTubeVideos.ListenPosition > 0",
                    "unplayed"    => " AND YouTubeVideos.Completed = 0 AND YouTubeVideos.Hidden = 0 AND COALESCE(YouTubeVideos.ListenPosition, 0) = 0",
                    _             => "",
                };
                let sql = format!(
                    "SELECT
                        p.PodcastID as podcastid,
                        p.PodcastName as podcastname,
                        p.ArtworkURL as artworkurl,
                        COUNT(*) AS episode_count,
                        CAST(COALESCE(SUM(downloads.size), 0) AS SIGNED) AS total_size
                    FROM (
                        SELECT ep.PodcastID as podcastid, DownloadedEpisodes.DownloadedSize as size
                        FROM DownloadedEpisodes
                        INNER JOIN Episodes ON DownloadedEpisodes.EpisodeID = Episodes.EpisodeID
                        INNER JOIN Podcasts ep ON Episodes.FeedID = ep.FeedID AND ep.UserID = DownloadedEpisodes.UserID
                        LEFT JOIN UserEpisodeHistory ON DownloadedEpisodes.EpisodeID = UserEpisodeHistory.EpisodeID AND DownloadedEpisodes.UserID = UserEpisodeHistory.UserID
                        WHERE DownloadedEpisodes.UserID = ?{ep_search}{ep_filter}

                        UNION ALL

                        SELECT YouTubeVideos.PodcastID as podcastid, DownloadedVideos.DownloadedSize as size
                        FROM DownloadedVideos
                        INNER JOIN YouTubeVideos ON DownloadedVideos.VideoID = YouTubeVideos.VideoID
                        INNER JOIN Podcasts yp ON YouTubeVideos.PodcastID = yp.PodcastID
                        WHERE DownloadedVideos.UserID = ?{yt_search}{yt_filter}
                    ) downloads
                    INNER JOIN Podcasts p ON downloads.podcastid = p.PodcastID
                    GROUP BY p.PodcastID, p.PodcastName, p.ArtworkURL
                    ORDER BY p.PodcastName ASC",
                );

                // SAFETY: see Postgres branch.
                let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.as_str()));
                for _ in 0..2 {
                    q = q.bind(user_id);
                    for t in &terms {
                        q = q.bind(t.clone()).bind(t.clone());
                    }
                }
                let rows = q.fetch_all(pool).await?;

                let mut summaries = Vec::new();
                for row in rows {
                    summaries.push(crate::handlers::podcasts::PodcastDownloadSummary {
                        podcastid: row.try_get("podcastid")?,
                        podcastname: row.try_get("podcastname")?,
                        artworkurl: row.try_get("artworkurl").ok(),
                        episode_count: row.try_get::<i64, _>("episode_count")?,
                        total_size: row.try_get::<i64, _>("total_size").unwrap_or(0),
                    });
                }
                Ok(summaries)
            },
        })
    }

    /// One page of a user's downloads. `podcast_id` 0 means every podcast.
    #[allow(clippy::too_many_arguments)]
    pub async fn get_podcast_downloads_paged(
        &self,
        user_id: i32,
        podcast_id: i32,
        limit: i64,
        offset: i64,
        search: &str,
        filter: &str,
        sort_by: &str,
        sort_order: &str,
    ) -> AppResult<(Vec<crate::handlers::podcasts::DownloadedEpisode>, i64)> {
        let terms = download_search_terms(search);
        let order_by = download_order_by(sort_by, sort_order);
        // Applied to the merged set, so the aliases cover episodes and videos alike.
        let filter_clause = match filter {
            "completed"   => " WHERE completed = TRUE",
            "in_progress" => " WHERE completed = FALSE AND hidden = FALSE AND listenduration IS NOT NULL AND listenduration > 0",
            "unplayed"    => " WHERE completed = FALSE AND hidden = FALSE AND COALESCE(listenduration, 0) = 0",
            _             => "",
        };
        dialect_match!(self, {
            pg(pool) => {
                // $1 user, $2 podcast (0 = all), $3 limit, $4 offset, terms from $5.
                let ep_search = pg_term_clauses("\"Episodes\".episodetitle", "\"Podcasts\".podcastname", 5, terms.len());
                let yt_search = pg_term_clauses("\"YouTubeVideos\".videotitle", "\"Podcasts\".podcastname", 5, terms.len());
                let sql = format!(
                    r#"SELECT *, COUNT(*) OVER() AS total_count FROM (
                        SELECT
                            "Podcasts".podcastid as podcastid,
                            "Podcasts".podcastname as podcastname,
                            "Podcasts".artworkurl as artworkurl,
                            "Episodes".episodeid as episodeid,
                            "Episodes".episodetitle as episodetitle,
                            "Episodes".episodepubdate as episodepubdate,
                            "Episodes".episodedescription as episodedescription,
                            CASE
                                WHEN "Podcasts".usepodcastcoverscustomized = TRUE AND "Podcasts".usepodcastcovers = TRUE THEN "Podcasts".artworkurl
                                WHEN "Users".usepodcastcovers = TRUE THEN "Podcasts".artworkurl
                                ELSE "Episodes".episodeartwork
                            END as episodeartwork,
                            "Episodes".episodeurl as episodeurl,
                            "Episodes".episodeduration as episodeduration,
                            "Podcasts".podcastindexid as podcastindexid,
                            "Podcasts".websiteurl as websiteurl,
                            "DownloadedEpisodes".downloadedlocation as downloadedlocation,
                            "DownloadedEpisodes".downloadeddate as downloadeddate,
                            "UserEpisodeHistory".listenduration as listenduration,
                            COALESCE((SELECT ues.completed FROM "UserEpisodeState" ues WHERE ues.episodeid = "Episodes".episodeid AND ues.userid = "Podcasts".userid), FALSE) as completed,
                            EXISTS (SELECT 1 FROM "UserEpisodeState" hs WHERE hs.episodeid = "Episodes".episodeid AND hs.userid = "Podcasts".userid AND hs.hidden = TRUE) as hidden,
                            CASE WHEN "SavedEpisodes".episodeid IS NOT NULL THEN TRUE ELSE FALSE END AS saved,
                            CASE WHEN "EpisodeQueue".episodeid IS NOT NULL THEN TRUE ELSE FALSE END AS queued,
                            TRUE as downloaded,
                            FALSE as is_youtube,
                            "Episodes".is_video as is_video
                        FROM "DownloadedEpisodes"
                        INNER JOIN "Episodes" ON "DownloadedEpisodes".episodeid = "Episodes".episodeid
                        INNER JOIN "Podcasts" ON "Episodes".feedid = "Podcasts".feedid AND "Podcasts".userid = "DownloadedEpisodes".userid
                        LEFT JOIN "Users" ON "Podcasts".userid = "Users".userid
                        LEFT JOIN "UserEpisodeHistory" ON
                            "DownloadedEpisodes".episodeid = "UserEpisodeHistory".episodeid
                            AND "DownloadedEpisodes".userid = "UserEpisodeHistory".userid
                        LEFT JOIN "SavedEpisodes" ON
                            "DownloadedEpisodes".episodeid = "SavedEpisodes".episodeid
                            AND "SavedEpisodes".userid = $1
                        LEFT JOIN "EpisodeQueue" ON
                            "DownloadedEpisodes".episodeid = "EpisodeQueue".episodeid
                            AND "EpisodeQueue".userid = $1
                            AND "EpisodeQueue".is_youtube = FALSE
                        WHERE "DownloadedEpisodes".userid = $1
                        AND ($2 = 0 OR "Podcasts".podcastid = $2){ep_search}

                        UNION ALL

                        SELECT
                            "Podcasts".podcastid as podcastid,
                            "Podcasts".podcastname as podcastname,
                            "Podcasts".artworkurl as artworkurl,
                            "YouTubeVideos".videoid as episodeid,
                            "YouTubeVideos".videotitle as episodetitle,
                            "YouTubeVideos".publishedat as episodepubdate,
                            "YouTubeVideos".videodescription as episodedescription,
                            CASE
                                WHEN "Podcasts".usepodcastcoverscustomized = TRUE AND "Podcasts".usepodcastcovers = TRUE THEN "Podcasts".artworkurl
                                WHEN "Users".usepodcastcovers = TRUE THEN "Podcasts".artworkurl
                                ELSE "YouTubeVideos".thumbnailurl
                            END as episodeartwork,
                            "YouTubeVideos".videourl as episodeurl,
                            "YouTubeVideos".duration as episodeduration,
                            "Podcasts".podcastindexid as podcastindexid,
                            "Podcasts".websiteurl as websiteurl,
                            "DownloadedVideos".downloadedlocation as downloadedlocation,
                            "DownloadedVideos".downloadeddate as downloadeddate,
                            "YouTubeVideos".listenposition as listenduration,
                            "YouTubeVideos".completed as completed,
                            "YouTubeVideos".hidden as hidden,
                            CASE WHEN "SavedVideos".videoid IS NOT NULL THEN TRUE ELSE FALSE END AS saved,
                            CASE WHEN "EpisodeQueue".episodeid IS NOT NULL AND "EpisodeQueue".is_youtube = TRUE THEN TRUE ELSE FALSE END AS queued,
                            TRUE as downloaded,
                            TRUE as is_youtube,
                            TRUE as is_video
                        FROM "DownloadedVideos"
                        INNER JOIN "YouTubeVideos" ON "DownloadedVideos".videoid = "YouTubeVideos".videoid
                        INNER JOIN "Podcasts" ON "YouTubeVideos".podcastid = "Podcasts".podcastid
                        LEFT JOIN "Users" ON "Podcasts".userid = "Users".userid
                        LEFT JOIN "SavedVideos" ON
                            "DownloadedVideos".videoid = "SavedVideos".videoid
                            AND "SavedVideos".userid = $1
                        LEFT JOIN "EpisodeQueue" ON
                            "DownloadedVideos".videoid = "EpisodeQueue".episodeid
                            AND "EpisodeQueue".userid = $1
                            AND "EpisodeQueue".is_youtube = TRUE
                        WHERE "DownloadedVideos".userid = $1
                        AND ($2 = 0 OR "Podcasts".podcastid = $2){yt_search}
                    ) combined{filter_clause}
                    ORDER BY {order_by}
                    LIMIT $3 OFFSET $4"#,
                );

                // SAFETY: sql is built from static literals, numbered placeholders and the
                // whitelisted sort column; search terms are bound, never interpolated.
                let mut q = q::query(sqlx::AssertSqlSafe(sql.as_str()))
                    .bind(user_id)
                    .bind(podcast_id)
                    .bind(limit)
                    .bind(offset);
                for t in &terms {
                    q = q.bind(t.clone());
                }
                let rows = q.fetch_all(pool).await?;

                let total: i64 = rows.first()
                    .and_then(|r| r.try_get::<i64, _>("total_count").ok())
                    .unwrap_or(0);

                let mut episodes = Vec::new();
                for row in rows {
                    episodes.push(crate::handlers::podcasts::DownloadedEpisode {
                        podcastid: row.try_get("podcastid")?,
                        podcastname: row.try_get("podcastname")?,
                        artworkurl: row.try_get("artworkurl").ok(),
                        episodeid: row.try_get("episodeid")?,
                        episodetitle: row.try_get("episodetitle")?,
                        episodepubdate: {
                            let naive = row.try_get::<chrono::NaiveDateTime, _>("episodepubdate")?;
                            naive.format("%Y-%m-%dT%H:%M:%S").to_string()
                        },
                        episodedescription: row.try_get("episodedescription")?,
                        episodeartwork: row.try_get("episodeartwork").ok(),
                        episodeurl: row.try_get("episodeurl")?,
                        episodeduration: row.try_get("episodeduration")?,
                        podcastindexid: row.try_get("podcastindexid").ok(),
                        websiteurl: row.try_get("websiteurl").ok(),
                        downloadedlocation: row.try_get("downloadedlocation")?,
                        listenduration: row.try_get("listenduration").ok(),
                        completed: row.try_get("completed")?,
                        saved: row.try_get("saved")?,
                        queued: row.try_get("queued")?,
                        downloaded: row.try_get("downloaded")?,
                        is_youtube: row.try_get("is_youtube")?,
                        is_video: row.try_get("is_video")?,
                    });
                }
                Ok((episodes, total))
            },
            mysql(pool) => {
                // Binds follow textual order: per branch the joins' user ids, the podcast
                // filter twice, then every term twice; limit and offset last.
                let ep_search = mysql_term_clauses("Episodes.EpisodeTitle", "Podcasts.PodcastName", terms.len());
                let yt_search = mysql_term_clauses("YouTubeVideos.VideoTitle", "Podcasts.PodcastName", terms.len());
                let sql = format!(
                    "SELECT *, COUNT(*) OVER() AS total_count FROM (
                        SELECT
                            Podcasts.PodcastID as podcastid,
                            Podcasts.PodcastName as podcastname,
                            Podcasts.ArtworkURL as artworkurl,
                            Episodes.EpisodeID as episodeid,
                            Episodes.EpisodeTitle as episodetitle,
                            Episodes.EpisodePubDate as episodepubdate,
                            Episodes.EpisodeDescription as episodedescription,
                            CASE
                                WHEN Podcasts.UsePodcastCoversCustomized = 1 AND Podcasts.UsePodcastCovers = 1 THEN Podcasts.ArtworkURL
                                WHEN Users.UsePodcastCovers = 1 THEN Podcasts.ArtworkURL
                                ELSE Episodes.EpisodeArtwork
                            END as episodeartwork,
                            Episodes.EpisodeURL as episodeurl,
                            Episodes.EpisodeDuration as episodeduration,
                            Podcasts.PodcastIndexID as podcastindexid,
                            Podcasts.WebsiteURL as websiteurl,
                            DownloadedEpisodes.DownloadedLocation as downloadedlocation,
                            DownloadedEpisodes.DownloadedDate as downloadeddate,
                            UserEpisodeHistory.ListenDuration as listenduration,
                            COALESCE((SELECT ues.Completed FROM UserEpisodeState ues WHERE ues.EpisodeID = Episodes.EpisodeID AND ues.UserID = Podcasts.UserID), 0) as completed,
                            EXISTS (SELECT 1 FROM UserEpisodeState hs WHERE hs.EpisodeID = Episodes.EpisodeID AND hs.UserID = Podcasts.UserID AND hs.Hidden = 1) as hidden,
                            CASE WHEN SavedEpisodes.EpisodeID IS NOT NULL THEN TRUE ELSE FALSE END AS saved,
                            CASE WHEN EpisodeQueue.EpisodeID IS NOT NULL THEN TRUE ELSE FALSE END AS queued,
                            TRUE as downloaded,
                            FALSE as is_youtube,
                            Episodes.IsVideo as is_video
                        FROM DownloadedEpisodes
                        INNER JOIN Episodes ON DownloadedEpisodes.EpisodeID = Episodes.EpisodeID
                        INNER JOIN Podcasts ON Episodes.FeedID = Podcasts.FeedID AND Podcasts.UserID = DownloadedEpisodes.UserID
                        LEFT JOIN Users ON Podcasts.UserID = Users.UserID
                        LEFT JOIN UserEpisodeHistory ON
                            DownloadedEpisodes.EpisodeID = UserEpisodeHistory.EpisodeID
                            AND DownloadedEpisodes.UserID = UserEpisodeHistory.UserID
                        LEFT JOIN SavedEpisodes ON
                            DownloadedEpisodes.EpisodeID = SavedEpisodes.EpisodeID
                            AND SavedEpisodes.UserID = ?
                        LEFT JOIN EpisodeQueue ON
                            DownloadedEpisodes.EpisodeID = EpisodeQueue.EpisodeID
                            AND EpisodeQueue.UserID = ?
                            AND EpisodeQueue.is_youtube = FALSE
                        WHERE DownloadedEpisodes.UserID = ?
                        AND (? = 0 OR Podcasts.PodcastID = ?){ep_search}

                        UNION ALL

                        SELECT
                            Podcasts.PodcastID as podcastid,
                            Podcasts.PodcastName as podcastname,
                            Podcasts.ArtworkURL as artworkurl,
                            YouTubeVideos.VideoID as episodeid,
                            YouTubeVideos.VideoTitle as episodetitle,
                            YouTubeVideos.PublishedAt as episodepubdate,
                            YouTubeVideos.VideoDescription as episodedescription,
                            CASE
                                WHEN Podcasts.UsePodcastCoversCustomized = 1 AND Podcasts.UsePodcastCovers = 1 THEN Podcasts.ArtworkURL
                                WHEN Users.UsePodcastCovers = 1 THEN Podcasts.ArtworkURL
                                ELSE YouTubeVideos.ThumbnailURL
                            END as episodeartwork,
                            YouTubeVideos.VideoURL as episodeurl,
                            YouTubeVideos.Duration as episodeduration,
                            Podcasts.PodcastIndexID as podcastindexid,
                            Podcasts.WebsiteURL as websiteurl,
                            DownloadedVideos.DownloadedLocation as downloadedlocation,
                            DownloadedVideos.DownloadedDate as downloadeddate,
                            YouTubeVideos.ListenPosition as listenduration,
                            YouTubeVideos.Completed as completed,
                            YouTubeVideos.Hidden as hidden,
                            CASE WHEN SavedVideos.VideoID IS NOT NULL THEN TRUE ELSE FALSE END AS saved,
                            CASE WHEN EpisodeQueue.EpisodeID IS NOT NULL AND EpisodeQueue.is_youtube = TRUE THEN TRUE ELSE FALSE END AS queued,
                            TRUE as downloaded,
                            TRUE as is_youtube,
                            TRUE as is_video
                        FROM DownloadedVideos
                        INNER JOIN YouTubeVideos ON DownloadedVideos.VideoID = YouTubeVideos.VideoID
                        INNER JOIN Podcasts ON YouTubeVideos.PodcastID = Podcasts.PodcastID
                        LEFT JOIN Users ON Podcasts.UserID = Users.UserID
                        LEFT JOIN SavedVideos ON
                            DownloadedVideos.VideoID = SavedVideos.VideoID
                            AND SavedVideos.UserID = ?
                        LEFT JOIN EpisodeQueue ON
                            DownloadedVideos.VideoID = EpisodeQueue.EpisodeID
                            AND EpisodeQueue.UserID = ?
                            AND EpisodeQueue.is_youtube = TRUE
                        WHERE DownloadedVideos.UserID = ?
                        AND (? = 0 OR Podcasts.PodcastID = ?){yt_search}
                    ) combined{filter_clause}
                    ORDER BY {order_by}
                    LIMIT ? OFFSET ?",
                );

                // SAFETY: see Postgres branch.
                let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.as_str()));
                for _ in 0..2 {
                    q = q
                        .bind(user_id)
                        .bind(user_id)
                        .bind(user_id)
                        .bind(podcast_id)
                        .bind(podcast_id);
                    for t in &terms {
                        q = q.bind(t.clone()).bind(t.clone());
                    }
                }
                let rows = q
                    .bind(limit)
                    .bind(offset)
                    .fetch_all(pool)
                    .await?;

                let total: i64 = rows.first()
                    .and_then(|r| r.try_get::<i64, _>("total_count").ok())
                    .unwrap_or(0);

                let mut episodes = Vec::new();
                for row in rows {
                    episodes.push(crate::handlers::podcasts::DownloadedEpisode {
                        podcastid: row.try_get("podcastid")?,
                        podcastname: row.try_get("podcastname")?,
                        artworkurl: row.try_get("artworkurl").ok(),
                        episodeid: row.try_get("episodeid")?,
                        episodetitle: row.try_get("episodetitle")?,
                        episodepubdate: {
                            let naive = row.try_get::<chrono::NaiveDateTime, _>("episodepubdate")?;
                            naive.format("%Y-%m-%dT%H:%M:%S").to_string()
                        },
                        episodedescription: row.try_get("episodedescription")?,
                        episodeartwork: row.try_get("episodeartwork").ok(),
                        episodeurl: row.try_get("episodeurl")?,
                        episodeduration: row.try_get("episodeduration")?,
                        podcastindexid: row.try_get("podcastindexid").ok(),
                        websiteurl: row.try_get("websiteurl").ok(),
                        downloadedlocation: row.try_get("downloadedlocation")?,
                        listenduration: row.try_get("listenduration").ok(),
                        completed: row.try_get("completed")?,
                        saved: row.try_get("saved")?,
                        queued: row.try_get("queued")?,
                        downloaded: row.try_get("downloaded")?,
                        is_youtube: row.try_get("is_youtube")?,
                        is_video: row.try_get("is_video")?,
                    });
                }
                Ok((episodes, total))
            },
        })
    }

    // Check if episode is already downloaded
    pub async fn check_downloaded(&self, user_id: i32, episode_id: i32, is_youtube: bool) -> AppResult<bool> {
        dialect_match!(self, {
            pg(pool) => {
                let query = if is_youtube {
                    r#"SELECT COUNT(*) as count FROM "DownloadedVideos" WHERE userid = $1 AND videoid = $2"#
                } else {
                    r#"SELECT COUNT(*) as count FROM "DownloadedEpisodes" WHERE userid = $1 AND episodeid = $2"#
                };
                
                let row = q::query(query)
                    .bind(user_id)
                    .bind(episode_id)
                    .fetch_one(pool)
                    .await?;
                    
                let count: i64 = row.try_get("count")?;
                Ok(count > 0)
            },
            mysql(pool) => {
                let query = if is_youtube {
                    "SELECT COUNT(*) as count FROM DownloadedVideos WHERE UserID = ? AND VideoID = ?"
                } else {
                    "SELECT COUNT(*) as count FROM DownloadedEpisodes WHERE UserID = ? AND EpisodeID = ?"
                };
                
                let row = sqlx::query(query)
                    .bind(user_id)
                    .bind(episode_id)
                    .fetch_one(pool)
                    .await?;
                    
                let count: i64 = row.try_get("count")?;
                Ok(count > 0)
            },
        })
    }

    // Fetch the filesystem path stored for a downloaded video before deleting it
    pub async fn get_video_download_location(&self, user_id: i32, video_id: i32) -> AppResult<Option<String>> {
        dialect_match!(self, {
            pg(pool) => {
                let row = q::query(r#"SELECT downloadedlocation FROM "DownloadedVideos" WHERE userid = $1 AND videoid = $2"#)
                    .bind(user_id)
                    .bind(video_id)
                    .fetch_optional(pool)
                    .await?;
                Ok(row.and_then(|r| r.try_get::<Option<String>, _>("downloadedlocation").ok().flatten()))
            },
            mysql(pool) => {
                let row = sqlx::query("SELECT DownloadedLocation FROM DownloadedVideos WHERE UserID = ? AND VideoID = ?")
                    .bind(user_id)
                    .bind(video_id)
                    .fetch_optional(pool)
                    .await?;
                Ok(row.and_then(|r| r.try_get::<Option<String>, _>("DownloadedLocation").ok().flatten()))
            },
        })
    }

    // Delete downloaded episode
    // Returns whether a download row was removed.
    pub async fn delete_episode(&self, user_id: i32, episode_id: i32, is_youtube: bool) -> AppResult<bool> {
        dialect_match!(self, {
            pg(pool) => {
                let deleted = if is_youtube {
                    let result = q::query(r#"DELETE FROM "DownloadedVideos" WHERE userid = $1 AND videoid = $2"#)
                        .bind(user_id)
                        .bind(episode_id)
                        .execute(pool)
                        .await?;

                    // Only update UserStats if a row was actually deleted
                    if result.rows_affected() > 0 {
                        q::query(r#"UPDATE "UserStats" SET episodesdownloaded = episodesdownloaded - 1 WHERE userid = $1"#)
                            .bind(user_id)
                            .execute(pool)
                            .await?;
                    }
                    result.rows_affected() > 0
                } else {
                    let result = q::query(r#"DELETE FROM "DownloadedEpisodes" WHERE userid = $1 AND episodeid = $2"#)
                        .bind(user_id)
                        .bind(episode_id)
                        .execute(pool)
                        .await?;

                    // Only update UserStats if a row was actually deleted
                    if result.rows_affected() > 0 {
                        q::query(r#"UPDATE "UserStats" SET episodesdownloaded = episodesdownloaded - 1 WHERE userid = $1"#)
                            .bind(user_id)
                            .execute(pool)
                            .await?;
                    }
                    result.rows_affected() > 0
                };
                Ok(deleted)
            },
            mysql(pool) => {
                let deleted = if is_youtube {
                    let result = sqlx::query("DELETE FROM DownloadedVideos WHERE UserID = ? AND VideoID = ?")
                        .bind(user_id)
                        .bind(episode_id)
                        .execute(pool)
                        .await?;

                    // Only update UserStats if a row was actually deleted
                    if result.rows_affected() > 0 {
                        sqlx::query("UPDATE UserStats SET EpisodesDownloaded = EpisodesDownloaded - 1 WHERE UserID = ?")
                            .bind(user_id)
                            .execute(pool)
                            .await?;
                    }
                    result.rows_affected() > 0
                } else {
                    let result = sqlx::query("DELETE FROM DownloadedEpisodes WHERE UserID = ? AND EpisodeID = ?")
                        .bind(user_id)
                        .bind(episode_id)
                        .execute(pool)
                        .await?;

                    // Only update UserStats if a row was actually deleted
                    if result.rows_affected() > 0 {
                        sqlx::query("UPDATE UserStats SET EpisodesDownloaded = EpisodesDownloaded - 1 WHERE UserID = ?")
                            .bind(user_id)
                            .execute(pool)
                            .await?;
                    }
                    result.rows_affected() > 0
                };
                Ok(deleted)
            },
        })
    }

    // Get download status for user
    pub async fn get_download_status(&self, user_id: i32) -> AppResult<serde_json::Value> {
        dialect_match!(self, {
            pg(pool) => {
                // Get active download tasks
                let rows = q::query(
                    r#"SELECT taskid, tasktype, progress, status FROM "UserTasks" 
                       WHERE userid = $1 AND tasktype IN ('download_episode', 'download_video', 'download_all_episodes', 'download_all_videos') 
                       AND status IN ('pending', 'running')"#
                )
                .bind(user_id)
                .fetch_all(pool)
                .await?;
                
                let mut tasks = Vec::new();
                for row in rows {
                    tasks.push(serde_json::json!({
                        "task_id": row.try_get::<String, _>("taskid")?,
                        "task_type": row.try_get::<String, _>("tasktype")?,
                        "progress": row.try_get::<Option<i32>, _>("progress")?,
                        "status": row.try_get::<String, _>("status")?
                    }));
                }
                
                Ok(serde_json::json!({ "active_downloads": tasks }))
            },
            mysql(pool) => {
                // Get active download tasks
                let rows = sqlx::query(
                    "SELECT TaskID, TaskType, Progress, Status FROM UserTasks 
                     WHERE UserID = ? AND TaskType IN ('download_episode', 'download_video', 'download_all_episodes', 'download_all_videos') 
                     AND Status IN ('pending', 'running')"
                )
                .bind(user_id)
                .fetch_all(pool)
                .await?;
                
                let mut tasks = Vec::new();
                for row in rows {
                    tasks.push(serde_json::json!({
                        "task_id": row.try_get::<String, _>("TaskID")?,
                        "task_type": row.try_get::<String, _>("TaskType")?,
                        "progress": row.try_get::<Option<i32>, _>("Progress")?,
                        "status": row.try_get::<String, _>("Status")?
                    }));
                }
                
                Ok(serde_json::json!({ "active_downloads": tasks }))
            },
        })
    }

    // Add news feed if not already added - matches Python add_news_feed_if_not_added function exactly

    // Cleanup old episodes - matches Python cleanup_old_episodes function exactly
    pub async fn cleanup_old_episodes(&self) -> AppResult<()> {
        self.cleanup_expired_shared_episodes().await?;
        Ok(())
    }

    // Auto-delete server downloads older than the resolved retention window (#655).
    //
    // Resolution mirrors the PlaybackSpeed pattern: for each downloaded item, the effective
    // retention is the per-podcast AutoDownloadDeleteDays when AutoDownloadDeleteCustomized is
    // set, otherwise the user's default. A resolved value of 0 means "never delete". The DB row
    // goes first (reusing delete_episode, which also decrements UserStats.EpisodesDownloaded), then
    // its file. local:// feeds are never touched.
    pub async fn auto_delete_old_downloads(&self) -> AppResult<()> {
        let now = chrono::Utc::now().naive_utc();
        let mut deleted: u64 = 0;

        for (user_id, content_id, location, downloaded_date, feed_url, effective_days) in
            self.auto_delete_candidates_episodes().await?
        {
            if Self::should_auto_delete(now, downloaded_date, effective_days, feed_url.as_deref()) {
                self.delete_episode(user_id, content_id, false).await?;
                self.remove_download_file(location.as_deref()).await;
                deleted += 1;
            }
        }

        // A video's audio is the shared copy streaming plays from; only the row goes.
        for (user_id, content_id, _location, downloaded_date, feed_url, effective_days) in
            self.auto_delete_candidates_videos().await?
        {
            if Self::should_auto_delete(now, downloaded_date, effective_days, feed_url.as_deref()) {
                self.delete_episode(user_id, content_id, true).await?;
                deleted += 1;
            }
        }

        if deleted > 0 {
            tracing::info!("Auto-delete: removed {} server download(s) past their retention window", deleted);
        }
        Ok(())
    }

    // How many server downloads of these episodes auto_delete_finished_downloads would remove
    // once the user completes them now.
    pub async fn count_downloads_deleted_when_finished(&self, user_id: i32, episodes: &[i32]) -> AppResult<u64> {
        let mut count = 0;
        for chunk in episodes.chunks(1000) {
            let ids = chunk.iter().map(i32::to_string).collect::<Vec<_>>().join(",");
            // SAFETY: only integers and fixed conditions are formatted in.
            count += dialect_match!(self, {
                pg(pool) => q::query_scalar::<i64>(sqlx::AssertSqlSafe(format!(
                    r#"SELECT COUNT(DISTINCT de.episodeid)
                       FROM "DownloadedEpisodes" de
                       JOIN "Episodes" e ON e.episodeid = de.episodeid
                       JOIN "Podcasts" p ON p.feedid = e.feedid AND p.userid = de.userid
                       JOIN "Users" u ON u.userid = de.userid
                       WHERE de.userid = $1 AND de.episodeid IN ({ids}) AND {}"#,
                    deleted_when_finished(false, "NOW()"))))
                    .bind(user_id).fetch_one(pool).await?,
                mysql(pool) => sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
                    "SELECT COUNT(DISTINCT de.EpisodeID)
                     FROM DownloadedEpisodes de
                     JOIN Episodes e ON e.EpisodeID = de.EpisodeID
                     JOIN Podcasts p ON p.FeedID = e.FeedID AND p.UserID = de.UserID
                     JOIN Users u ON u.UserID = de.UserID
                     WHERE de.UserID = ? AND de.EpisodeID IN ({ids}) AND {}",
                    deleted_when_finished(true, "NOW()"))))
                    .bind(user_id).fetch_one(pool).await?,
            }) as u64;
        }
        Ok(count)
    }

    // Delete server downloads of episodes the user has finished, when "delete when finished" is
    // on for that podcast (per-podcast AutoDeleteOnComplete, else the user's default). Only
    // downloads made before the episode was finished count, so re-downloading a finished episode
    // to hear it again keeps it, and an hour's grace lets the last minutes play out first.
    pub async fn auto_delete_finished_downloads(&self) -> AppResult<()> {
        let rows: Vec<(i32, i32, Option<String>)> = dialect_match!(self, {
            pg(pool) => q::query(sqlx::AssertSqlSafe(format!(
                r#"SELECT de.userid, de.episodeid, de.downloadedlocation
                   FROM "DownloadedEpisodes" de
                   JOIN "UserEpisodeState" s ON s.userid = de.userid AND s.episodeid = de.episodeid AND s.completed
                   JOIN "Episodes" e ON e.episodeid = de.episodeid
                   JOIN "Podcasts" p ON p.feedid = e.feedid AND p.userid = de.userid
                   JOIN "Users" u ON u.userid = de.userid
                   WHERE {} AND (s.completedat IS NULL OR s.completedat < NOW() - INTERVAL '1 hour')"#,
                deleted_when_finished(false, "s.completedat"),
            )))
            .fetch_all(pool)
            .await?
            .iter()
            .map(|r| (
                r.try_get("userid").unwrap_or(0),
                r.try_get("episodeid").unwrap_or(0),
                r.try_get("downloadedlocation").unwrap_or(None),
            ))
            .collect(),
            mysql(pool) => sqlx::query(sqlx::AssertSqlSafe(format!(
                "SELECT de.UserID, de.EpisodeID, de.DownloadedLocation
                 FROM DownloadedEpisodes de
                 JOIN UserEpisodeState s ON s.UserID = de.UserID AND s.EpisodeID = de.EpisodeID AND s.Completed = 1
                 JOIN Episodes e ON e.EpisodeID = de.EpisodeID
                 JOIN Podcasts p ON p.FeedID = e.FeedID AND p.UserID = de.UserID
                 JOIN Users u ON u.UserID = de.UserID
                 WHERE {} AND (s.CompletedAt IS NULL OR s.CompletedAt < NOW() - INTERVAL 1 HOUR)",
                deleted_when_finished(true, "s.CompletedAt"),
            )))
            .fetch_all(pool)
            .await?
            .iter()
            .map(|r| (
                r.try_get("UserID").unwrap_or(0),
                r.try_get("EpisodeID").unwrap_or(0),
                r.try_get("DownloadedLocation").unwrap_or(None),
            ))
            .collect(),
        });

        let mut deleted = 0;
        for (user_id, episode_id, location) in rows {
            self.delete_episode(user_id, episode_id, false).await?;
            self.remove_download_file(location.as_deref()).await;
            deleted += 1;
        }
        if deleted > 0 {
            tracing::info!("Auto-delete: removed {} server download(s) of finished episodes", deleted);
        }
        Ok(())
    }

    // Keep only the newest N automatic downloads of each podcast (#655), N being the podcast's
    // KeepLatestDownloads or else the user's default (0 = keep all). Downloads the user started
    // are neither counted nor removed. An older download stays while it is saved, in a
    // collection, queued or partly played, and for an hour after it was last played. `only`
    // limits it to one user's downloads of the podcast an episode belongs to.
    pub async fn prune_auto_downloads(&self, only: Option<(i32, i32)>) -> AppResult<u64> {
        type Row = (i32, i32, i32, Option<String>, i32, bool);
        let (user, episode) = only.unwrap_or((0, 0));
        // Newest first within each user's podcast.
        let rows: Vec<Row> = dialect_match!(self, {
            pg(pool) => q::query_as(
                r#"SELECT de.userid, p.podcastid, de.episodeid, de.downloadedlocation,
                          COALESCE(p.keeplatestdownloads, u.keeplatestdownloads) AS keep,
                          (EXISTS (SELECT 1 FROM "SavedEpisodes" x WHERE x.userid = de.userid AND x.episodeid = de.episodeid)
                           OR EXISTS (SELECT 1 FROM "CollectionEpisodes" x JOIN "Collections" c ON c.collectionid = x.collectionid
                                      WHERE x.episodeid = de.episodeid AND c.userid = de.userid)
                           OR EXISTS (SELECT 1 FROM "EpisodeQueue" x WHERE x.userid = de.userid AND x.episodeid = de.episodeid AND x.is_youtube = FALSE)
                           OR EXISTS (SELECT 1 FROM "UserEpisodeHistory" x WHERE x.userid = de.userid AND x.episodeid = de.episodeid
                                      AND (x.listendate > NOW() - INTERVAL '1 hour'
                                           OR (x.listenduration > 0 AND NOT EXISTS (
                                               SELECT 1 FROM "UserEpisodeState" s
                                               WHERE s.userid = de.userid AND s.episodeid = de.episodeid AND s.completed))))) AS in_use
                   FROM "DownloadedEpisodes" de
                   JOIN "Episodes" e ON e.episodeid = de.episodeid
                   JOIN "Podcasts" p ON p.feedid = e.feedid AND p.userid = de.userid
                   JOIN "Users" u ON u.userid = de.userid
                   WHERE de.autodownloaded = TRUE
                     AND COALESCE(p.keeplatestdownloads, u.keeplatestdownloads) > 0
                     AND p.feedurl NOT LIKE 'local://%'
                     AND ($1 = 0 OR (de.userid = $1 AND e.feedid = (SELECT feedid FROM "Episodes" WHERE episodeid = $2)))
                   ORDER BY de.userid, p.podcastid, COALESCE(e.episodepubdate, de.downloadeddate) DESC, de.episodeid DESC"#,
            )
            .bind(user)
            .bind(episode)
            .fetch_all(pool)
            .await?,
            mysql(pool) => sqlx::query_as(
                "SELECT de.UserID, p.PodcastID, de.EpisodeID, de.DownloadedLocation,
                        COALESCE(p.KeepLatestDownloads, u.KeepLatestDownloads) AS keep_latest,
                        (EXISTS (SELECT 1 FROM SavedEpisodes x WHERE x.UserID = de.UserID AND x.EpisodeID = de.EpisodeID)
                         OR EXISTS (SELECT 1 FROM CollectionEpisodes x JOIN Collections c ON c.CollectionID = x.CollectionID
                                    WHERE x.EpisodeID = de.EpisodeID AND c.UserID = de.UserID)
                         OR EXISTS (SELECT 1 FROM EpisodeQueue x WHERE x.UserID = de.UserID AND x.EpisodeID = de.EpisodeID AND x.is_youtube = 0)
                         OR EXISTS (SELECT 1 FROM UserEpisodeHistory x WHERE x.UserID = de.UserID AND x.EpisodeID = de.EpisodeID
                                    AND (x.ListenDate > NOW() - INTERVAL 1 HOUR
                                         OR (x.ListenDuration > 0 AND NOT EXISTS (
                                             SELECT 1 FROM UserEpisodeState s
                                             WHERE s.UserID = de.UserID AND s.EpisodeID = de.EpisodeID AND s.Completed = 1))))) AS in_use
                 FROM DownloadedEpisodes de
                 JOIN Episodes e ON e.EpisodeID = de.EpisodeID
                 JOIN Podcasts p ON p.FeedID = e.FeedID AND p.UserID = de.UserID
                 JOIN Users u ON u.UserID = de.UserID
                 WHERE de.AutoDownloaded = 1
                   AND COALESCE(p.KeepLatestDownloads, u.KeepLatestDownloads) > 0
                   AND p.FeedURL NOT LIKE 'local://%'
                   AND (? = 0 OR (de.UserID = ? AND e.FeedID = (SELECT FeedID FROM Episodes WHERE EpisodeID = ?)))
                 ORDER BY de.UserID, p.PodcastID, COALESCE(e.EpisodePubDate, de.DownloadedDate) DESC, de.EpisodeID DESC",
            )
            .bind(user)
            .bind(user)
            .bind(episode)
            .fetch_all(pool)
            .await?,
        });

        let mut deleted = 0;
        let mut podcast = None;
        let mut rank = 0;
        for (user_id, podcast_id, episode_id, location, keep, in_use) in rows {
            if podcast != Some((user_id, podcast_id)) {
                podcast = Some((user_id, podcast_id));
                rank = 0;
            }
            rank += 1;
            if rank <= keep || in_use {
                continue;
            }
            if self.delete_episode(user_id, episode_id, false).await? {
                deleted += 1;
            }
            self.remove_download_file(location.as_deref()).await;
        }
        if deleted > 0 {
            tracing::info!("Auto-delete: removed {} automatic download(s) beyond the newest to keep", deleted);
        }
        Ok(deleted)
    }

    // Of a podcast's new episodes, those auto-download should fetch: all of them, or with a
    // limit on automatic downloads only the ones that would be among the newest N, so nothing is
    // fetched just to be removed again.
    pub async fn episodes_worth_auto_downloading(&self, user_id: i32, podcast_id: i32, new: &[i32]) -> AppResult<Vec<i32>> {
        let (keep, _) = self.get_keep_latest_downloads(user_id, Some(podcast_id)).await?;
        if keep <= 0 || new.is_empty() {
            return Ok(new.to_vec());
        }
        let ids = new.iter().map(i32::to_string).collect::<Vec<_>>().join(", ");
        // SAFETY: only integers are formatted in.
        let newest: Vec<i32> = dialect_match!(self, {
            pg(pool) => q::query_scalar(sqlx::AssertSqlSafe(format!(
                r#"SELECT e.episodeid FROM "Episodes" e
                   LEFT JOIN "DownloadedEpisodes" de ON de.episodeid = e.episodeid AND de.userid = $1 AND de.autodownloaded = TRUE
                   WHERE e.feedid = (SELECT feedid FROM "Podcasts" WHERE podcastid = $2)
                     AND (de.episodeid IS NOT NULL OR e.episodeid IN ({ids}))
                   ORDER BY COALESCE(e.episodepubdate, de.downloadeddate, CURRENT_TIMESTAMP) DESC, e.episodeid DESC
                   LIMIT {keep}"#
            )))
            .bind(user_id)
            .bind(podcast_id)
            .fetch_all(pool)
            .await?,
            mysql(pool) => sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                "SELECT e.EpisodeID FROM Episodes e
                 LEFT JOIN DownloadedEpisodes de ON de.EpisodeID = e.EpisodeID AND de.UserID = ? AND de.AutoDownloaded = 1
                 WHERE e.FeedID = (SELECT FeedID FROM Podcasts WHERE PodcastID = ?)
                   AND (de.EpisodeID IS NOT NULL OR e.EpisodeID IN ({ids}))
                 ORDER BY COALESCE(e.EpisodePubDate, de.DownloadedDate, CURRENT_TIMESTAMP) DESC, e.EpisodeID DESC
                 LIMIT {keep}"
            )))
            .bind(user_id)
            .bind(podcast_id)
            .fetch_all(pool)
            .await?,
        });
        Ok(new.iter().copied().filter(|id| newest.contains(id)).collect())
    }

    // The user asked for an episode auto-download already fetched: it's theirs to keep now.
    pub async fn mark_download_manual(&self, user_id: i32, episode_id: i32) -> AppResult<()> {
        dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "DownloadedEpisodes" SET autodownloaded = FALSE WHERE userid = $1 AND episodeid = $2"#)
                    .bind(user_id)
                    .bind(episode_id)
                    .execute(pool)
                    .await?;
            },
            mysql(pool) => {
                sqlx::query("UPDATE DownloadedEpisodes SET AutoDownloaded = 0 WHERE UserID = ? AND EpisodeID = ?")
                    .bind(user_id)
                    .bind(episode_id)
                    .execute(pool)
                    .await?;
            },
        });
        Ok(())
    }

    // Decide whether a single downloaded item is due for auto-deletion.
    pub(super) fn should_auto_delete(
        now: chrono::NaiveDateTime,
        downloaded_date: Option<chrono::NaiveDateTime>,
        effective_days: i32,
        feed_url: Option<&str>,
    ) -> bool {
        if effective_days <= 0 {
            return false; // 0 = retention disabled for this item
        }
        if feed_url.map_or(false, |f| f.starts_with("local://")) {
            return false; // never delete user-managed local media
        }
        match downloaded_date {
            Some(dt) => dt < now - chrono::Duration::days(effective_days as i64),
            None => false,
        }
    }

    // Remove a download's file after its row is gone. Users sharing a download each have their own
    // link to it, so the audio itself stays until the last one goes. A file another download row
    // still points at stays, and so does anything in the local media folder.
    pub(crate) async fn remove_download_file(&self, path: Option<&str>) {
        let Some(path) = path.filter(|p| !p.is_empty()) else { return };
        if std::path::Path::new(path).starts_with(crate::paths::local_media_dir()) {
            return;
        }
        match self.download_rows_with_path(path).await {
            Ok(0) => {}
            Ok(_) => {
                tracing::debug!("Keeping {}: another download uses it", path);
                return;
            }
            Err(e) => {
                tracing::error!("Could not check who else uses {}, keeping it: {}", path, e);
                return;
            }
        }
        match tokio::fs::remove_file(path).await {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tracing::error!("Could not remove downloaded file {}: {}", path, e),
        }
    }

    async fn download_rows_with_path(&self, path: &str) -> AppResult<i64> {
        Ok(dialect_match!(self, {
            pg(pool) => {
                q::query_scalar(r#"SELECT COUNT(*) FROM "DownloadedEpisodes" WHERE downloadedlocation = $1"#)
                    .bind(path)
                    .fetch_one(pool)
                    .await?
            },
            mysql(pool) => {
                sqlx::query_scalar("SELECT COUNT(*) FROM DownloadedEpisodes WHERE DownloadedLocation = ?")
                    .bind(path)
                    .fetch_one(pool)
                    .await?
            },
        }))
    }

    // Candidate podcast-episode downloads with their resolved retention window.
    // Returns (user_id, episode_id, location, downloaded_date, feed_url, effective_days).
    pub(super) async fn auto_delete_candidates_episodes(
        &self,
    ) -> AppResult<Vec<(i32, i32, Option<String>, Option<chrono::NaiveDateTime>, Option<String>, i32)>> {
        let mut out = Vec::new();
        dialect_match!(self, {
            pg(pool) => {
                let rows = q::query(
                    r#"SELECT de.userid AS user_id, de.episodeid AS content_id,
                              de.downloadedlocation AS location, de.downloadeddate AS downloaded_date,
                              p.feedurl AS feed_url,
                              CASE WHEN p.autodownloaddeletecustomized THEN p.autodownloaddeletedays
                                   ELSE u.autodownloaddeletedays END AS effective_days
                       FROM "DownloadedEpisodes" de
                       JOIN "Episodes" e ON e.episodeid = de.episodeid
                       JOIN "Podcasts" p ON p.feedid = e.feedid AND p.userid = de.userid
                       JOIN "Users" u ON u.userid = de.userid"#,
                )
                .fetch_all(pool)
                .await?;
                for row in &rows {
                    out.push((
                        row.try_get::<i32, _>("user_id").unwrap_or(0),
                        row.try_get::<i32, _>("content_id").unwrap_or(0),
                        row.try_get::<Option<String>, _>("location").unwrap_or(None),
                        row.try_get::<Option<chrono::NaiveDateTime>, _>("downloaded_date").unwrap_or(None),
                        row.try_get::<Option<String>, _>("feed_url").unwrap_or(None),
                        row.try_get::<i32, _>("effective_days").unwrap_or(0),
                    ));
                }
            },
            mysql(pool) => {
                let rows = sqlx::query(
                    "SELECT de.UserID AS user_id, de.EpisodeID AS content_id,
                            de.DownloadedLocation AS location, CAST(de.DownloadedDate AS DATETIME) AS downloaded_date,
                            p.FeedURL AS feed_url,
                            CAST(CASE WHEN p.AutoDownloadDeleteCustomized THEN p.AutoDownloadDeleteDays
                                      ELSE u.AutoDownloadDeleteDays END AS SIGNED) AS effective_days
                     FROM DownloadedEpisodes de
                     JOIN Episodes e ON e.EpisodeID = de.EpisodeID
                     JOIN Podcasts p ON p.FeedID = e.FeedID AND p.UserID = de.UserID
                     JOIN Users u ON u.UserID = de.UserID",
                )
                .fetch_all(pool)
                .await?;
                for row in &rows {
                    out.push((
                        row.try_get::<i32, _>("user_id").unwrap_or(0),
                        row.try_get::<i32, _>("content_id").unwrap_or(0),
                        row.try_get::<Option<String>, _>("location").unwrap_or(None),
                        row.try_get::<Option<chrono::NaiveDateTime>, _>("downloaded_date").unwrap_or(None),
                        row.try_get::<Option<String>, _>("feed_url").unwrap_or(None),
                        row.try_get::<i64, _>("effective_days").map(|v| v as i32).unwrap_or(0),
                    ));
                }
            },
        });
        Ok(out)
    }

    // Candidate YouTube-video downloads with their resolved retention window.
    // Returns (user_id, video_id, location, downloaded_date, feed_url, effective_days).
    pub(super) async fn auto_delete_candidates_videos(
        &self,
    ) -> AppResult<Vec<(i32, i32, Option<String>, Option<chrono::NaiveDateTime>, Option<String>, i32)>> {
        let mut out = Vec::new();
        dialect_match!(self, {
            pg(pool) => {
                let rows = q::query(
                    r#"SELECT dv.userid AS user_id, dv.videoid AS content_id,
                              dv.downloadedlocation AS location, dv.downloadeddate AS downloaded_date,
                              p.feedurl AS feed_url,
                              CASE WHEN p.autodownloaddeletecustomized THEN p.autodownloaddeletedays
                                   ELSE u.autodownloaddeletedays END AS effective_days
                       FROM "DownloadedVideos" dv
                       JOIN "YouTubeVideos" v ON v.videoid = dv.videoid
                       JOIN "Podcasts" p ON p.podcastid = v.podcastid
                       JOIN "Users" u ON u.userid = dv.userid"#,
                )
                .fetch_all(pool)
                .await?;
                for row in &rows {
                    out.push((
                        row.try_get::<i32, _>("user_id").unwrap_or(0),
                        row.try_get::<i32, _>("content_id").unwrap_or(0),
                        row.try_get::<Option<String>, _>("location").unwrap_or(None),
                        row.try_get::<Option<chrono::NaiveDateTime>, _>("downloaded_date").unwrap_or(None),
                        row.try_get::<Option<String>, _>("feed_url").unwrap_or(None),
                        row.try_get::<i32, _>("effective_days").unwrap_or(0),
                    ));
                }
            },
            mysql(pool) => {
                let rows = sqlx::query(
                    "SELECT dv.UserID AS user_id, dv.VideoID AS content_id,
                            dv.DownloadedLocation AS location, CAST(dv.DownloadedDate AS DATETIME) AS downloaded_date,
                            p.FeedURL AS feed_url,
                            CAST(CASE WHEN p.AutoDownloadDeleteCustomized THEN p.AutoDownloadDeleteDays
                                      ELSE u.AutoDownloadDeleteDays END AS SIGNED) AS effective_days
                     FROM DownloadedVideos dv
                     JOIN YouTubeVideos v ON v.VideoID = dv.VideoID
                     JOIN Podcasts p ON p.PodcastID = v.PodcastID
                     JOIN Users u ON u.UserID = dv.UserID",
                )
                .fetch_all(pool)
                .await?;
                for row in &rows {
                    out.push((
                        row.try_get::<i32, _>("user_id").unwrap_or(0),
                        row.try_get::<i32, _>("content_id").unwrap_or(0),
                        row.try_get::<Option<String>, _>("location").unwrap_or(None),
                        row.try_get::<Option<chrono::NaiveDateTime>, _>("downloaded_date").unwrap_or(None),
                        row.try_get::<Option<String>, _>("feed_url").unwrap_or(None),
                        row.try_get::<i64, _>("effective_days").map(|v| v as i32).unwrap_or(0),
                    ));
                }
            },
        });
        Ok(out)
    }

    // Get YouTube video location - matches Python get_youtube_video_location function exactly
    pub async fn get_youtube_video_location(
        &self,
        episode_id: i32,
        user_id: i32,
    ) -> AppResult<Option<String>> {
        info!("Looking up YouTube video location for episode_id: {}, user_id: {}", episode_id, user_id);
        
        let youtube_id = dialect_match!(self, {
            pg(pool) => {
                let row = q::query(r#"
                    SELECT "YouTubeVideos".youtubevideoid
                    FROM "YouTubeVideos"
                    INNER JOIN "Podcasts" ON "YouTubeVideos".podcastid = "Podcasts".podcastid
                    WHERE "YouTubeVideos".videoid = $1 AND "Podcasts".userid = $2
                "#)
                .bind(episode_id)
                .bind(user_id)
                .fetch_optional(pool)
                .await?;

                if let Some(row) = row {
                    row.try_get::<String, _>("youtubevideoid")?
                } else {
                    return Ok(None);
                }
            },
            mysql(pool) => {
                let row = sqlx::query(r#"
                    SELECT YouTubeVideos.YouTubeVideoID
                    FROM YouTubeVideos
                    INNER JOIN Podcasts ON YouTubeVideos.PodcastID = Podcasts.PodcastID
                    WHERE YouTubeVideos.VideoID = ? AND Podcasts.UserID = ?
                "#)
                .bind(episode_id)
                .bind(user_id)
                .fetch_optional(pool)
                .await?;

                if let Some(row) = row {
                    row.try_get::<String, _>("YouTubeVideoID")?
                } else {
                    return Ok(None);
                }
            },
        });

        debug!("Found YouTube ID: {}", youtube_id);

        let file_path = format!("{}/{}.mp3", crate::paths::youtube_downloads_dir(), youtube_id);
        let file_path_double = format!("{}/{}.mp3.mp3", crate::paths::youtube_downloads_dir(), youtube_id);

        debug!("Checking paths: {} and {}", file_path, file_path_double);

        if tokio::fs::metadata(&file_path).await.is_ok() {
            debug!("Found file at {}", file_path);
            Ok(Some(file_path))
        } else if tokio::fs::metadata(&file_path_double).await.is_ok() {
            debug!("Found file at {}", file_path_double);
            Ok(Some(file_path_double))
        } else {
            debug!("No file found for YouTube ID: {}", youtube_id);
            Ok(None)
        }
    }

    // Get download location - matches Python get_download_location function exactly
    pub async fn get_download_location(
        &self,
        episode_id: i32,
        user_id: i32,
    ) -> AppResult<Option<String>> {
        info!("Looking up download location for episode_id: {}, user_id: {}", episode_id, user_id);
        
        dialect_match!(self, {
            pg(pool) => {
                let row = q::query(r#"SELECT downloadedlocation FROM "DownloadedEpisodes" WHERE episodeid = $1 AND userid = $2"#)
                    .bind(episode_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;
                
                if let Some(row) = row {
                    let location: String = row.try_get("downloadedlocation")?;
                    debug!("DownloadedLocation found: {}", location);
                    Ok(Some(location))
                } else {
                    debug!("No DownloadedLocation found for the given EpisodeID and UserID");
                    Ok(None)
                }
            },
            mysql(pool) => {
                let row = sqlx::query("SELECT DownloadedLocation FROM DownloadedEpisodes WHERE EpisodeID = ? AND UserID = ?")
                    .bind(episode_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;
                
                if let Some(row) = row {
                    let location: String = row.try_get("DownloadedLocation")?;
                    debug!("DownloadedLocation found: {}", location);
                    Ok(Some(location))
                } else {
                    debug!("No DownloadedLocation found for the given EpisodeID and UserID");
                    Ok(None)
                }
            },
        })
    }
}

/// Whitespace-separated search terms as LIKE patterns; every term must match the title or the
/// podcast name, so "kerr law" finds "We now have Kerr's Law".
fn download_search_terms(search: &str) -> Vec<String> {
    search
        .split_whitespace()
        .take(8)
        .map(|t| format!("%{}%", t))
        .collect()
}

fn pg_term_clauses(title: &str, name: &str, first: usize, n: usize) -> String {
    (0..n)
        .map(|i| format!(" AND ({title} ILIKE ${k} OR {name} ILIKE ${k})", k = first + i))
        .collect()
}

fn mysql_term_clauses(title: &str, name: &str, n: usize) -> String {
    (0..n)
        .map(|_| format!(" AND ({title} LIKE ? OR {name} LIKE ?)"))
        .collect()
}

/// ORDER BY for the merged downloads set, from a whitelist; episodeid breaks ties so pages
/// don't overlap.
fn download_order_by(sort_by: &str, sort_order: &str) -> String {
    let dir = if sort_order.eq_ignore_ascii_case("asc") { "ASC" } else { "DESC" };
    let col = match sort_by {
        "title" => "LOWER(episodetitle)",
        "duration" => "episodeduration",
        "downloaded" => "downloadeddate",
        _ => "episodepubdate",
    };
    format!("{col} {dir}, episodeid {dir}")
}
