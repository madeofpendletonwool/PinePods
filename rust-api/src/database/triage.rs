//! Keeping unwanted episodes out of the way: hidden episodes, podcasts left out of the main feed,
//! and marking a back catalogue as completed.
//!
//! A hidden episode is one the user won't listen to. It isn't completed: it only disappears from
//! the feed, the inbox, smart playlists, unplayed counts and RSS feeds. It still shows on its
//! podcast's page with the `hidden` filter, in search, and wherever the user put it themselves
//! (queue, saved, downloads, collections, history).

use super::*;

/// Ids per statement.
const ID_CHUNK: usize = 1000;

/// Condition that the user of podcast `p` hasn't hidden episode `e`.
pub(super) fn not_hidden(mysql: bool) -> &'static str {
    if mysql {
        "NOT EXISTS (SELECT 1 FROM UserEpisodeState hs WHERE hs.EpisodeID = e.EpisodeID AND hs.UserID = p.UserID AND hs.Hidden = 1)"
    } else {
        r#"NOT EXISTS (SELECT 1 FROM "UserEpisodeState" hs WHERE hs.episodeid = e.episodeid AND hs.userid = p.userid AND hs.hidden = TRUE)"#
    }
}

/// Whether a smart playlist picks podcasts; no list, or -1 in it, means all of them.
pub(super) fn picks_podcasts(podcast_ids: Option<&[i32]>) -> bool {
    podcast_ids.is_some_and(|ids| !ids.is_empty() && !ids.contains(&-1))
}

/// Conditions for a smart playlist on episode `e` of podcast `p` with the user's history `h`.
/// Hidden episodes never show. A podcast left out of the feed counts only in playlists that pick
/// podcasts or labels; one that covers every podcast keeps just the episodes already started.
pub(super) fn playlist_conditions(podcast_ids: Option<&[i32]>, label_ids: &[i32], mysql: bool) -> Vec<String> {
    let mut out = vec![not_hidden(mysql).to_string()];
    if !picks_podcasts(podcast_ids) && label_ids.is_empty() {
        out.push(if mysql { "(p.FeedEnabled = 1 OR h.ListenDuration > 0)" } else { "(p.feedenabled = TRUE OR h.listenduration > 0)" }.to_string());
    }
    out
}

/// What completing a podcast covers.
pub struct CompletedPodcast {
    pub changed: u64,
    /// With a preview: the server downloads "delete when finished" would remove afterwards.
    pub downloads_deleted: Option<u64>,
}

/// Which episodes a bulk completion covers.
enum Scope<'a> {
    Ids(&'a [i32]),
    /// Every episode of these podcasts, only those published before the time if there is one.
    Podcasts(&'a [i32], Option<chrono::NaiveDateTime>),
}

impl Scope<'_> {
    fn before(&self) -> Option<chrono::NaiveDateTime> {
        match self {
            Scope::Ids(_) => None,
            Scope::Podcasts(_, before) => *before,
        }
    }

    /// Condition on item column `id`, its date and podcast `p`; `mark` is the date's placeholder.
    fn sql(&self, id: &str, date: &str, mark: &str) -> String {
        let list = |ids: &[i32]| if ids.is_empty() { "NULL".to_string() } else { id_list(ids) };
        match self {
            Scope::Ids(ids) => format!("{id} IN ({})", list(ids)),
            Scope::Podcasts(ids, before) => {
                let before = before.map(|_| format!(" AND {date} < {mark}")).unwrap_or_default();
                format!("p.podcastid IN ({}){before}", list(ids))
            }
        }
    }
}

fn id_list(ids: &[i32]) -> String {
    ids.iter().map(i32::to_string).collect::<Vec<_>>().join(",")
}

impl DatabasePool {
    /// Hide episodes (`(id, is_youtube)`) and take them out of the queue. Ids that aren't the
    /// user's are skipped. Returns how many weren't hidden already.
    pub async fn hide_episodes(&self, user_id: i32, episodes: &[(i32, bool)]) -> AppResult<u64> {
        let changed = self.set_hidden(user_id, episodes, true).await?;
        self.dequeue_episodes(user_id, episodes).await?;
        Ok(changed)
    }

    /// Put hidden episodes back. Returns how many were hidden.
    pub async fn unhide_episodes(&self, user_id: i32, episodes: &[(i32, bool)]) -> AppResult<u64> {
        self.set_hidden(user_id, episodes, false).await
    }

    async fn set_hidden(&self, user_id: i32, episodes: &[(i32, bool)], hidden: bool) -> AppResult<u64> {
        let of = |youtube: bool| episodes.iter().filter(|e| e.1 == youtube).map(|e| e.0).collect::<Vec<_>>();
        let mut changed = 0;
        for chunk in of(false).chunks(ID_CHUNK) {
            let ids = id_list(chunk);
            changed += dialect_match!(self, {
                pg(pool) => {
                    let sql = if hidden {
                        format!(r#"INSERT INTO "UserEpisodeState" (userid, episodeid, hidden)
                                   SELECT DISTINCT p.userid, e.episodeid, TRUE
                                   FROM "Episodes" e JOIN "Podcasts" p ON p.feedid = e.feedid
                                   WHERE p.userid = $1 AND e.episodeid IN ({ids})
                                   ON CONFLICT (userid, episodeid) DO UPDATE SET hidden = TRUE
                                   WHERE "UserEpisodeState".hidden = FALSE"#)
                    } else {
                        format!(r#"UPDATE "UserEpisodeState" SET hidden = FALSE WHERE userid = $1 AND hidden = TRUE AND episodeid IN ({ids})"#)
                    };
                    q::query(sqlx::AssertSqlSafe(sql)).bind(user_id).execute(pool).await?.rows_affected()
                },
                mysql(pool) => {
                    if hidden {
                        // Only rows that change, so each counts once: an upsert reports updates as two.
                        let sql = format!(
                            "SELECT DISTINCT e.EpisodeID FROM Episodes e JOIN Podcasts p ON p.FeedID = e.FeedID
                             WHERE p.UserID = ? AND e.EpisodeID IN ({ids}) AND {}", not_hidden(true));
                        let found: Vec<i32> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(user_id).fetch_all(pool).await?;
                        if !found.is_empty() {
                            let rows = found.iter().map(|id| format!("({user_id}, {id}, 1)")).collect::<Vec<_>>().join(", ");
                            let sql = format!("INSERT INTO UserEpisodeState (UserID, EpisodeID, Hidden) VALUES {rows} ON DUPLICATE KEY UPDATE Hidden = 1");
                            sqlx::query(sqlx::AssertSqlSafe(sql)).execute(pool).await?;
                        }
                        found.len() as u64
                    } else {
                        let sql = format!("UPDATE UserEpisodeState SET Hidden = 0 WHERE UserID = ? AND Hidden = 1 AND EpisodeID IN ({ids})");
                        sqlx::query(sqlx::AssertSqlSafe(sql)).bind(user_id).execute(pool).await?.rows_affected()
                    }
                },
            });
        }
        for chunk in of(true).chunks(ID_CHUNK) {
            let ids = id_list(chunk);
            changed += dialect_match!(self, {
                pg(pool) => {
                    let sql = format!(
                        r#"UPDATE "YouTubeVideos" SET hidden = $1 WHERE hidden <> $1 AND videoid IN ({ids})
                           AND podcastid IN (SELECT podcastid FROM "Podcasts" WHERE userid = $2)"#
                    );
                    q::query(sqlx::AssertSqlSafe(sql)).bind(hidden).bind(user_id).execute(pool).await?.rows_affected()
                },
                mysql(pool) => {
                    let sql = format!(
                        "UPDATE YouTubeVideos SET Hidden = ? WHERE Hidden <> ? AND VideoID IN ({ids})
                         AND PodcastID IN (SELECT PodcastID FROM Podcasts WHERE UserID = ?)"
                    );
                    sqlx::query(sqlx::AssertSqlSafe(sql)).bind(hidden).bind(hidden).bind(user_id).execute(pool).await?.rows_affected()
                },
            });
        }
        if changed > 0 {
            self.forget_playlist_counts(user_id);
        }
        Ok(changed)
    }

    /// Take these episodes out of the user's queue.
    async fn dequeue_episodes(&self, user_id: i32, episodes: &[(i32, bool)]) -> AppResult<()> {
        let queued: Vec<(i32, bool)> = dialect_match!(self, {
            pg(pool) => q::query_as::<(i32, Option<bool>)>(r#"SELECT episodeid, is_youtube FROM "EpisodeQueue" WHERE userid = $1"#)
                .bind(user_id).fetch_all(pool).await?,
            mysql(pool) => sqlx::query_as::<_, (i32, Option<bool>)>("SELECT EpisodeID, is_youtube FROM EpisodeQueue WHERE UserID = ?")
                .bind(user_id).fetch_all(pool).await?,
        }).into_iter().map(|(id, yt)| (id, yt.unwrap_or(false))).collect();
        if queued.is_empty() {
            return Ok(());
        }
        let wanted: std::collections::HashSet<_> = episodes.iter().copied().collect();
        for (id, youtube) in queued.into_iter().filter(|e| wanted.contains(e)) {
            self.remove_queued_episode(id, user_id, youtube).await?;
        }
        Ok(())
    }

    /// Mark every episode and video of a podcast (and those merged into it) as completed, or only
    /// those published before `before`, the start of that day in the user's timezone. Hidden and
    /// already completed ones are left as they are. With `preview` nothing changes.
    pub async fn complete_podcast(&self, user_id: i32, podcast_id: i32, before: Option<chrono::NaiveDate>, preview: bool) -> AppResult<CompletedPodcast> {
        let before = match before {
            Some(day) => {
                let tz = self.get_time_info(user_id).await?.timezone.parse::<Tz>().unwrap_or(Tz::UTC);
                Some(super::listening_report::local_midnight(day, tz))
            }
            None => None,
        };
        let mut podcasts = vec![podcast_id];
        podcasts.extend(self.get_merged_podcast_ids(podcast_id).await?);
        let scope = Scope::Podcasts(&podcasts, before);
        let episodes = self.complete_scope(user_id, &scope, false, preview).await?;
        let videos = self.complete_scope(user_id, &scope, true, preview).await?;
        // Video downloads aren't part of that cleanup.
        let downloads_deleted = match preview {
            true => Some(self.count_downloads_deleted_when_finished(user_id, &episodes).await?),
            false => None,
        };
        Ok(CompletedPodcast { changed: (episodes.len() + videos.len()) as u64, downloads_deleted })
    }

    /// Which of these episodes or videos are in the user's podcasts.
    pub(super) async fn owned_episodes(&self, user_id: i32, ids: &[i32], youtube: bool) -> AppResult<Vec<i32>> {
        let mut owned = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(ID_CHUNK) {
            let list = id_list(chunk);
            owned.extend(dialect_match!(self, {
                pg(pool) => {
                    let sql = if youtube {
                        format!(r#"SELECT v.videoid FROM "YouTubeVideos" v JOIN "Podcasts" p ON p.podcastid = v.podcastid WHERE p.userid = $1 AND v.videoid IN ({list})"#)
                    } else {
                        format!(r#"SELECT DISTINCT e.episodeid FROM "Episodes" e JOIN "Podcasts" p ON p.feedid = e.feedid WHERE p.userid = $1 AND e.episodeid IN ({list})"#)
                    };
                    q::query_scalar::<i32>(sqlx::AssertSqlSafe(sql)).bind(user_id).fetch_all(pool).await?
                },
                mysql(pool) => {
                    let sql = if youtube {
                        format!("SELECT v.VideoID FROM YouTubeVideos v JOIN Podcasts p ON p.PodcastID = v.PodcastID WHERE p.UserID = ? AND v.VideoID IN ({list})")
                    } else {
                        format!("SELECT DISTINCT e.EpisodeID FROM Episodes e JOIN Podcasts p ON p.FeedID = e.FeedID WHERE p.UserID = ? AND e.EpisodeID IN ({list})")
                    };
                    sqlx::query_scalar::<_, i32>(sqlx::AssertSqlSafe(sql)).bind(user_id).fetch_all(pool).await?
                },
            }));
        }
        Ok(owned)
    }

    /// Mark episodes as completed without counting them as listened to: no history, no listening
    /// time, and not among the episodes statistics and Rewind call finished.
    pub(super) async fn complete_unheard(&self, user_id: i32, ids: &[i32], youtube: bool) -> AppResult<()> {
        for chunk in ids.chunks(ID_CHUNK) {
            self.complete_scope(user_id, &Scope::Ids(chunk), youtube, false).await?;
        }
        Ok(())
    }

    /// Returns the ids it completed, or would with `preview`.
    async fn complete_scope(&self, user_id: i32, scope: &Scope<'_>, youtube: bool, preview: bool) -> AppResult<Vec<i32>> {
        let before = scope.before();
        // Hidden episodes someone marks one by one do complete; a whole podcast skips them.
        let skip_hidden = matches!(scope, Scope::Podcasts(..));
        let ids: Vec<i32> = dialect_match!(self, {
            pg(pool) => {
                let sql = if youtube {
                    format!(r#"SELECT v.videoid FROM "YouTubeVideos" v JOIN "Podcasts" p ON p.podcastid = v.podcastid
                               WHERE p.userid = $1 AND COALESCE(v.completed, FALSE) = FALSE{} AND {}"#,
                        if skip_hidden { " AND v.hidden = FALSE" } else { "" }, scope.sql("v.videoid", "v.publishedat", "$2"))
                } else {
                    format!(r#"SELECT DISTINCT e.episodeid FROM "Episodes" e JOIN "Podcasts" p ON p.feedid = e.feedid
                               WHERE p.userid = $1 AND {}
                                 AND NOT EXISTS (SELECT 1 FROM "UserEpisodeState" s WHERE s.userid = $1 AND s.episodeid = e.episodeid AND (s.completed = TRUE{}))"#,
                        scope.sql("e.episodeid", "e.episodepubdate", "$2"), if skip_hidden { " OR s.hidden = TRUE" } else { "" })
                };
                let mut query = q::query_scalar::<i32>(sqlx::AssertSqlSafe(sql)).bind(user_id);
                if let Some(at) = before {
                    query = query.bind(at);
                }
                query.fetch_all(pool).await?
            },
            mysql(pool) => {
                let sql = if youtube {
                    format!("SELECT v.VideoID FROM YouTubeVideos v JOIN Podcasts p ON p.PodcastID = v.PodcastID
                             WHERE p.UserID = ? AND COALESCE(v.Completed, 0) = 0{} AND {}",
                        if skip_hidden { " AND v.Hidden = 0" } else { "" }, scope.sql("v.VideoID", "v.PublishedAt", "?"))
                } else {
                    format!("SELECT DISTINCT e.EpisodeID FROM Episodes e JOIN Podcasts p ON p.FeedID = e.FeedID
                             WHERE p.UserID = ? AND {}
                               AND NOT EXISTS (SELECT 1 FROM UserEpisodeState s WHERE s.UserID = p.UserID AND s.EpisodeID = e.EpisodeID AND (s.Completed = 1{}))",
                        scope.sql("e.EpisodeID", "e.EpisodePubDate", "?"), if skip_hidden { " OR s.Hidden = 1" } else { "" })
                };
                let mut query = sqlx::query_scalar::<_, i32>(sqlx::AssertSqlSafe(sql)).bind(user_id);
                if let Some(at) = before {
                    query = query.bind(at);
                }
                query.fetch_all(pool).await?
            },
        });
        if preview || ids.is_empty() {
            return Ok(ids);
        }
        for chunk in ids.chunks(ID_CHUNK) {
            let list = id_list(chunk);
            dialect_match!(self, {
                pg(pool) => {
                    let sql = if youtube {
                        format!(r#"UPDATE "YouTubeVideos" SET completed = TRUE WHERE videoid IN ({list})"#)
                    } else {
                        format!(r#"INSERT INTO "UserEpisodeState" (userid, episodeid, completed, completedat, notlistened)
                                   SELECT {user_id}, episodeid, TRUE, NOW(), TRUE FROM "Episodes" WHERE episodeid IN ({list})
                                   ON CONFLICT (userid, episodeid) DO UPDATE SET
                                       completed = TRUE, completedat = EXCLUDED.completedat, notlistened = TRUE
                                   WHERE "UserEpisodeState".completed = FALSE"#)
                    };
                    q::query(sqlx::AssertSqlSafe(sql)).execute(pool).await?;
                },
                mysql(pool) => {
                    let sql = if youtube {
                        format!("UPDATE YouTubeVideos SET Completed = 1 WHERE VideoID IN ({list})")
                    } else {
                        // Assignments run left to right, so Completed changes last.
                        format!("INSERT INTO UserEpisodeState (UserID, EpisodeID, Completed, CompletedAt, NotListened)
                                 SELECT {user_id}, EpisodeID, 1, NOW(), 1 FROM Episodes WHERE EpisodeID IN ({list})
                                 ON DUPLICATE KEY UPDATE
                                     CompletedAt = IF(UserEpisodeState.Completed = 1, UserEpisodeState.CompletedAt, NOW()),
                                     NotListened = IF(UserEpisodeState.Completed = 1, UserEpisodeState.NotListened, 1),
                                     Completed = 1")
                    };
                    sqlx::query(sqlx::AssertSqlSafe(sql)).execute(pool).await?;
                },
            });
        }
        let done: Vec<_> = ids.iter().map(|id| (*id, youtube)).collect();
        self.dequeue_episodes(user_id, &done).await?;
        self.forget_playlist_counts(user_id);
        Ok(ids)
    }

    /// Whether a podcast's episodes show in the main feed; `None` when it isn't the user's.
    pub async fn get_podcast_feed_enabled(&self, podcast_id: i32, user_id: i32) -> AppResult<Option<bool>> {
        Ok(dialect_match!(self, {
            pg(pool) => {
                q::query_scalar::<bool>(r#"SELECT feedenabled FROM "Podcasts" WHERE podcastid = $1 AND userid = $2"#)
                    .bind(podcast_id).bind(user_id).fetch_optional(pool).await?
            },
            mysql(pool) => {
                sqlx::query_scalar::<_, bool>("SELECT FeedEnabled FROM Podcasts WHERE PodcastID = ? AND UserID = ?")
                    .bind(podcast_id).bind(user_id).fetch_optional(pool).await?
            },
        }))
    }

    /// Show a podcast in the main feed or leave it out. The caller has checked it's the user's.
    pub async fn set_podcast_feed_enabled(&self, podcast_id: i32, user_id: i32, enabled: bool) -> AppResult<()> {
        dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "Podcasts" SET feedenabled = $1 WHERE podcastid = $2 AND userid = $3"#)
                    .bind(enabled).bind(podcast_id).bind(user_id).execute(pool).await?;
            },
            mysql(pool) => {
                sqlx::query("UPDATE Podcasts SET FeedEnabled = ? WHERE PodcastID = ? AND UserID = ?")
                    .bind(enabled).bind(podcast_id).bind(user_id).execute(pool).await?;
            },
        });
        self.forget_playlist_counts(user_id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scopes_only_carry_ids_and_a_placeholder() {
        let day = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap().and_hms_opt(0, 0, 0);
        assert_eq!(Scope::Podcasts(&[4, 5], day).sql("e.id", "e.d", "?"), "p.podcastid IN (4,5) AND e.d < ?");
        assert_eq!(Scope::Podcasts(&[4], None).sql("e.id", "e.d", "?"), "p.podcastid IN (4)");
        assert_eq!(Scope::Ids(&[1, 2]).sql("e.id", "e.d", "?"), "e.id IN (1,2)");
        assert_eq!(Scope::Ids(&[]).sql("e.id", "e.d", "?"), "e.id IN (NULL)");
    }

    #[test]
    fn a_playlist_of_every_podcast_leaves_out_what_the_feed_does() {
        for mysql in [false, true] {
            assert_eq!(playlist_conditions(None, &[], mysql).len(), 2);
            assert_eq!(playlist_conditions(Some(&[-1]), &[], mysql).len(), 2);
            assert_eq!(playlist_conditions(Some(&[7]), &[], mysql).len(), 1);
            assert_eq!(playlist_conditions(None, &[3], mysql).len(), 1);
        }
    }
}
