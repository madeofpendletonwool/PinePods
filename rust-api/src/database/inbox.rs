//! The inbox (episodes the user hasn't dealt with yet) and episode labels.
//!
//! Nothing is written when an episode arrives: the inbox is every episode of a subscribed
//! podcast with its inbox on, released in the last `UserSettings.InboxDays` days, that the user
//! hasn't played, finished, hidden, queued, saved, downloaded or dismissed. Doing any of those anywhere
//! takes it out.
//!
//! Episodes the user adds by hand are kept in `InboxAdded`. They can be from any podcast they have a
//! row for, whatever its age and settings, and leave the same way. What was already true when one was
//! added (it was saved, say) doesn't count against it. They sort by when they were added.

use super::*;

/// Days the inbox reaches back when the user hasn't chosen.
pub const INBOX_DEFAULT_DAYS: i32 = 30;
/// The longest the inbox can reach back.
pub const INBOX_MAX_DAYS: i32 = 365;
/// Colours a label can have; clients map them onto their theme.
pub const LABEL_COLORS: &[&str] = &["blue", "green", "yellow", "orange", "red", "purple", "pink", "teal", "gray"];

/// Which inbox episodes a page, count or clear covers.
#[derive(Debug, Clone, Default)]
pub struct InboxFilter {
    /// Only episodes with this label.
    pub label_id: Option<i32>,
    /// Only episodes without any label (ignored with `label_id`).
    pub unlabeled: bool,
    pub podcast_id: Option<i32>,
    /// Oldest first instead of newest first.
    pub oldest_first: bool,
    /// Only these episodes and videos, `(id, is_youtube)`.
    pub only: Option<Vec<(i32, bool)>>,
}

fn id_list<'a>(ids: impl IntoIterator<Item = &'a i32>) -> String {
    let ids = ids.into_iter().map(i32::to_string).collect::<Vec<_>>();
    if ids.is_empty() { "NULL".to_string() } else { ids.join(",") }
}

#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct EpisodeLabel {
    pub label_id: i32,
    pub name: String,
    pub color: String,
    /// Episodes of the user's podcasts that have the label.
    pub episode_count: i64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct LabelAssignment {
    pub label_id: i32,
    pub episode_id: i32,
    pub is_youtube: bool,
}

/// The inbox query for one dialect: episodes (`e`) and videos (`v`) of podcast `p`, those that
/// arrived by themselves and those added by hand (`a`).
struct InboxSql {
    mysql: bool,
}

/// `(youtube, added by hand)` of each part of the union.
const PARTS: [(bool, bool); 4] = [(false, false), (true, false), (false, true), (true, true)];

impl InboxSql {
    fn t(&self, name: &str) -> String {
        if self.mysql { name.to_string() } else { format!("\"{name}\"") }
    }

    fn bool(&self, v: bool) -> &'static str {
        match (self.mysql, v) {
            (true, true) => "1",
            (true, false) => "0",
            (false, true) => "TRUE",
            (false, false) => "FALSE",
        }
    }

    fn from(&self, youtube: bool, added: bool) -> String {
        let (podcasts, items) = (self.t("Podcasts"), self.t(if youtube { "YouTubeVideos" } else { "Episodes" }));
        let own = if youtube { "p.podcastid = v.podcastid" } else { "p.feedid = e.feedid" };
        match (youtube, added) {
            (false, false) => format!("{items} e JOIN {podcasts} p ON {own}"),
            (true, false) => format!("{items} v JOIN {podcasts} p ON {own}"),
            (false, true) => format!(
                "{} a JOIN {items} e ON e.episodeid = a.episodeid JOIN {podcasts} p ON {own} AND p.userid = a.userid", self.t("InboxAdded")),
            (true, true) => format!(
                "{} a JOIN {items} v ON v.videoid = a.episodeid JOIN {podcasts} p ON {own} AND p.userid = a.userid", self.t("InboxAdded")),
        }
    }

    /// Whether user `user` saved, queued, downloaded and played item `id`, in that order: what takes
    /// an episode out unless it was already so when it was added by hand.
    fn handled(&self, user: &str, youtube: bool) -> [(&'static str, String); 4] {
        let exists = |table: &str, column: &str, id: &str, more: &str| {
            format!("EXISTS (SELECT 1 FROM {} x WHERE x.userid = {user} AND x.{column} = {id}{more})", self.t(table))
        };
        let queued = |id: &str| exists("EpisodeQueue", "episodeid", id, &format!(" AND x.is_youtube = {}", self.bool(youtube)));
        if youtube {
            [
                ("wassaved", exists("SavedVideos", "videoid", "v.videoid", "")),
                ("wasqueued", queued("v.videoid")),
                ("wasdownloaded", exists("DownloadedVideos", "videoid", "v.videoid", "")),
                ("wasplayed", "COALESCE(v.listenposition, 0) > 0".to_string()),
            ]
        } else {
            [
                ("wassaved", exists("SavedEpisodes", "episodeid", "e.episodeid", "")),
                ("wasqueued", queued("e.episodeid")),
                ("wasdownloaded", exists("DownloadedEpisodes", "episodeid", "e.episodeid", "")),
                ("wasplayed", exists("UserEpisodeHistory", "episodeid", "e.episodeid", " AND x.listenduration > 0")),
            ]
        }
    }

    /// The conditions for one part of the union.
    fn conditions(&self, user_id: i32, youtube: bool, added: bool, filter: &InboxFilter) -> String {
        let yt = self.bool(youtube);
        let id = if youtube { "v.videoid" } else { "e.episodeid" };
        let mut parts = vec![format!("p.userid = {user_id}")];
        if added {
            parts.push(format!("a.isyoutube = {yt}"));
        } else {
            parts.push(format!("p.subscribed = {}", self.bool(true)));
            parts.push(format!("p.inboxenabled = {}", self.bool(true)));
            parts.push(if youtube { "v.publishedat >= $1" } else { "e.episodepubdate >= $1" }.into());
            parts.push(format!(
                "NOT EXISTS (SELECT 1 FROM {} x WHERE x.userid = p.userid AND x.episodeid = {id} AND x.isyoutube = {yt})",
                self.t("InboxAdded")
            ));
        }
        if youtube {
            parts.push(format!("COALESCE(v.completed, {no}) = {no}", no = self.bool(false)));
            parts.push(format!("v.hidden = {}", self.bool(false)));
        } else {
            parts.push(format!(
                "NOT EXISTS (SELECT 1 FROM {} x WHERE x.userid = p.userid AND x.episodeid = e.episodeid AND (x.completed = {yes} OR x.hidden = {yes}))",
                self.t("UserEpisodeState"),
                yes = self.bool(true)
            ));
        }
        for (before, now) in self.handled("p.userid", youtube) {
            parts.push(if added { format!("(a.{before} = {} OR NOT ({now}))", self.bool(true)) } else { format!("NOT ({now})") });
        }
        parts.push(format!(
            "NOT EXISTS (SELECT 1 FROM {} x WHERE x.userid = p.userid AND x.episodeid = {id} AND x.isyoutube = {yt})",
            self.t("InboxDismissed")
        ));
        if let Some(label_id) = filter.label_id {
            parts.push(format!(
                "EXISTS (SELECT 1 FROM {} la WHERE la.userid = p.userid AND la.episodeid = {id} AND la.isyoutube = {yt} AND la.labelid = {label_id})",
                self.t("EpisodeLabelAssignments")
            ));
        } else if filter.unlabeled {
            parts.push(format!(
                "NOT EXISTS (SELECT 1 FROM {} la WHERE la.userid = p.userid AND la.episodeid = {id} AND la.isyoutube = {yt})",
                self.t("EpisodeLabelAssignments")
            ));
        }
        if let Some(podcast_id) = filter.podcast_id {
            parts.push(format!("p.podcastid = {podcast_id}"));
        }
        if let Some(only) = &filter.only {
            parts.push(format!("{id} IN ({})", id_list(only.iter().filter(|e| e.1 == youtube).map(|e| &e.0))));
        }
        let sql = parts.join(" AND ");
        // MySQL takes `?` placeholders; the cutoff is the only bound value.
        if self.mysql { sql.replace("$1", "?") } else { sql }
    }

    /// Ids of every inbox item: `episodeid`, `is_youtube`.
    fn ids(&self, user_id: i32, filter: &InboxFilter) -> String {
        PARTS
            .map(|(youtube, added)| {
                format!(
                    "SELECT {} AS episodeid, {} AS is_youtube FROM {} WHERE {}",
                    if youtube { "v.videoid" } else { "e.episodeid" },
                    self.bool(youtube),
                    self.from(youtube, added),
                    self.conditions(user_id, youtube, added, filter),
                )
            })
            .join(" UNION ALL ")
    }

    /// A page of inbox items in the shape of the feed's episodes.
    fn page(&self, user_id: i32, filter: &InboxFilter) -> String {
        let covers = |own: &str| {
            format!(
                "CASE WHEN p.usepodcastcoverscustomized = {t} AND p.usepodcastcovers = {t} THEN p.artworkurl
                      WHEN u.usepodcastcovers = {t} THEN p.artworkurl
                      ELSE COALESCE({own}, p.artworkurl) END",
                t = self.bool(true)
            )
        };
        let is_video = if self.mysql { "e.IsVideo" } else { "e.is_video" };
        let flag = |v: bool| if self.mysql { format!("CAST({} AS SIGNED)", self.bool(v)) } else { self.bool(v).to_string() };
        let video_flag = if self.mysql { format!("CAST(COALESCE({is_video}, 0) AS SIGNED)") } else { format!("COALESCE({is_video}, FALSE)") };
        let parts = PARTS.map(|(youtube, added)| {
            let columns = if youtube {
                format!(
                    "v.videotitle AS episodetitle, v.publishedat AS episodepubdate, COALESCE(v.videodescription, '') AS episodedescription,
                     {} AS episodeartwork, v.videourl AS episodeurl, COALESCE(v.duration, 0) AS episodeduration,
                     v.videoid AS episodeid, {yes} AS is_youtube, {yes} AS is_video",
                    covers("v.thumbnailurl"),
                    yes = flag(true),
                )
            } else {
                format!(
                    "e.episodetitle AS episodetitle, e.episodepubdate AS episodepubdate, COALESCE(e.episodedescription, '') AS episodedescription,
                     {} AS episodeartwork, e.episodeurl AS episodeurl, COALESCE(e.episodeduration, 0) AS episodeduration,
                     e.episodeid AS episodeid, {} AS is_youtube, {video_flag} AS is_video",
                    covers("e.episodeartwork"),
                    flag(false),
                )
            };
            // Nothing has been done with an episode that is here by itself; one added by hand can be
            // saved, say.
            let as_flag = |sql: &str| if self.mysql { format!("CAST(({sql}) AS SIGNED)") } else { format!("({sql})") };
            let [saved, queued, downloaded] = {
                let [(_, saved), (_, queued), (_, downloaded), _] = self.handled("p.userid", youtube);
                [saved, queued, downloaded].map(|now| if added { as_flag(&now) } else { flag(false) })
            };
            let listened = match (added, youtube) {
                (false, _) => "0".to_string(),
                (true, true) => "COALESCE(v.listenposition, 0)".to_string(),
                (true, false) => format!(
                    "COALESCE((SELECT MAX(x.listenduration) FROM {} x WHERE x.userid = p.userid AND x.episodeid = e.episodeid), 0)",
                    self.t("UserEpisodeHistory")
                ),
            };
            let listened = if self.mysql { as_flag(&listened) } else { listened };
            format!(
                "SELECT p.podcastid AS podcastid, p.podcastname AS podcastname, {columns}, {saved} AS saved, {queued} AS queued,
                        {downloaded} AS downloaded, {listened} AS listened, {} AS arrived
                 FROM {} LEFT JOIN {} u ON u.userid = p.userid
                 WHERE {}",
                match (added, youtube) {
                    (true, _) => "a.addedat",
                    (false, true) => "v.publishedat",
                    (false, false) => "e.episodepubdate",
                },
                self.from(youtube, added),
                self.t("Users"),
                self.conditions(user_id, youtube, added, filter),
            )
        });
        let order = if filter.oldest_first { "ASC" } else { "DESC" };
        // A date alone doesn't settle the order: episodes added together share one, and a page must
        // not repeat or skip any.
        format!(
            "SELECT * FROM ({}) inbox
             ORDER BY arrived {order}, episodepubdate {order}, episodeid {order}, is_youtube {order}
             LIMIT {} OFFSET {}",
            parts.join(" UNION ALL "),
            if self.mysql { "?" } else { "$2" },
            if self.mysql { "?" } else { "$3" },
        )
    }

    /// Adds these items by hand at a bound time. Adding one again starts it over.
    fn add(&self, user_id: i32, youtube: bool, ids: &[i32]) -> String {
        let (table, alias, id) = if youtube { ("YouTubeVideos", "v", "v.videoid") } else { ("Episodes", "e", "e.episodeid") };
        let handled = self.handled(&user_id.to_string(), youtube);
        let columns = handled.iter().map(|(c, _)| *c).collect::<Vec<_>>().join(", ");
        let values = handled.iter().map(|(_, now)| format!("({now})")).collect::<Vec<_>>().join(", ");
        let set = ["addedat"].into_iter().chain(handled.iter().map(|(c, _)| *c));
        let on_conflict = if self.mysql {
            format!("ON DUPLICATE KEY UPDATE {}", set.map(|c| format!("{c} = VALUES({c})")).collect::<Vec<_>>().join(", "))
        } else {
            format!("ON CONFLICT (userid, episodeid, isyoutube) DO UPDATE SET {}", set.map(|c| format!("{c} = EXCLUDED.{c}")).collect::<Vec<_>>().join(", "))
        };
        format!(
            "INSERT INTO {} (userid, episodeid, isyoutube, addedat, {columns})
             SELECT {user_id}, {id}, {}, {}, {values} FROM {} {alias} WHERE {id} IN ({}) {on_conflict}",
            self.t("InboxAdded"),
            self.bool(youtube),
            if self.mysql { "?" } else { "$1" },
            self.t(table),
            id_list(ids),
        )
    }
}

fn inbox_cutoff(days: i32) -> chrono::NaiveDateTime {
    let days = days.clamp(1, INBOX_MAX_DAYS);
    (chrono::Utc::now() - chrono::Duration::days(days as i64)).naive_utc()
}

/// `[1,2]` text from a playlist's LabelIDs column; empty when unset or unreadable.
pub fn parse_label_ids(raw: Option<&str>) -> Vec<i32> {
    raw.and_then(|s| serde_json::from_str::<Vec<i32>>(s).ok()).unwrap_or_default()
}

/// A smart playlist condition on episode `e` of podcast `p`: it has any of these labels.
pub fn playlist_label_condition(label_ids: &[i32], mysql: bool) -> Option<String> {
    if label_ids.is_empty() {
        return None;
    }
    let ids = label_ids.iter().map(|id| id.to_string()).collect::<Vec<_>>().join(",");
    Some(if mysql {
        format!("EXISTS (SELECT 1 FROM EpisodeLabelAssignments la WHERE la.UserID = p.UserID AND la.EpisodeID = e.EpisodeID AND la.IsYoutube = 0 AND la.LabelID IN ({ids}))")
    } else {
        format!("EXISTS (SELECT 1 FROM \"EpisodeLabelAssignments\" la WHERE la.userid = p.userid AND la.episodeid = e.episodeid AND la.isyoutube = FALSE AND la.labelid IN ({ids}))")
    })
}

impl DatabasePool {
    pub async fn get_inbox_days(&self, user_id: i32) -> AppResult<i32> {
        let days: Option<i32> = dialect_match!(self, {
            pg(pool) => {
                q::query_scalar::<Option<i32>>(r#"SELECT inboxdays FROM "UserSettings" WHERE userid = $1"#)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?
                    .flatten()
            },
            mysql(pool) => {
                sqlx::query_scalar::<_, Option<i32>>("SELECT InboxDays FROM UserSettings WHERE UserID = ?")
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?
                    .flatten()
            },
        });
        Ok(days.filter(|d| *d > 0).unwrap_or(INBOX_DEFAULT_DAYS).min(INBOX_MAX_DAYS))
    }

    pub async fn set_inbox_days(&self, user_id: i32, days: i32) -> AppResult<i32> {
        let days = days.clamp(1, INBOX_MAX_DAYS);
        dialect_match!(self, {
            pg(pool) => {
                q::query(r#"INSERT INTO "UserSettings" (userid, inboxdays, theme) VALUES ($1, $2, 'Nordic')
                            ON CONFLICT (userid) DO UPDATE SET inboxdays = EXCLUDED.inboxdays"#)
                    .bind(user_id)
                    .bind(days)
                    .execute(pool)
                    .await?;
            },
            mysql(pool) => {
                sqlx::query("INSERT INTO UserSettings (UserID, InboxDays, Theme) VALUES (?, ?, 'Nordic')
                             ON DUPLICATE KEY UPDATE InboxDays = VALUES(InboxDays)")
                    .bind(user_id)
                    .bind(days)
                    .execute(pool)
                    .await?;
            },
        });
        Ok(days)
    }

    /// Whether a podcast's new episodes land in the inbox; `None` when it isn't the user's.
    pub async fn get_podcast_inbox(&self, podcast_id: i32, user_id: i32) -> AppResult<Option<bool>> {
        Ok(dialect_match!(self, {
            pg(pool) => {
                q::query_scalar::<bool>(r#"SELECT inboxenabled FROM "Podcasts" WHERE podcastid = $1 AND userid = $2"#)
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?
            },
            mysql(pool) => {
                sqlx::query_scalar::<_, i64>("SELECT CAST(InboxEnabled AS SIGNED) FROM Podcasts WHERE PodcastID = ? AND UserID = ?")
                    .bind(podcast_id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?
                    .map(|v| v != 0)
            },
        }))
    }

    /// False when the podcast isn't the user's.
    pub async fn set_podcast_inbox(&self, podcast_id: i32, user_id: i32, enabled: bool) -> AppResult<bool> {
        let changed = dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "Podcasts" SET inboxenabled = $1 WHERE podcastid = $2 AND userid = $3"#)
                    .bind(enabled)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?
                    .rows_affected()
            },
            mysql(pool) => {
                // MySQL counts only changed rows, so an unchanged value is checked for separately.
                let n = sqlx::query("UPDATE Podcasts SET InboxEnabled = ? WHERE PodcastID = ? AND UserID = ?")
                    .bind(enabled)
                    .bind(podcast_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?
                    .rows_affected();
                if n == 0 && self.get_podcast_inbox(podcast_id, user_id).await?.is_some() { 1 } else { n }
            },
        });
        Ok(changed > 0)
    }

    /// One page of the inbox, and how many items it holds in all.
    pub async fn get_inbox(
        &self,
        user_id: i32,
        filter: &InboxFilter,
        limit: i64,
        offset: i64,
    ) -> AppResult<(Vec<crate::handlers::podcasts::Episode>, i64)> {
        let cutoff = inbox_cutoff(self.get_inbox_days(user_id).await?);
        let episode = |podcastid, podcastname, episodetitle, pubdate: chrono::NaiveDateTime, episodedescription, episodeartwork, episodeurl, episodeduration, episodeid, is_youtube, is_video, saved, queued, downloaded, listened: i32| {
            crate::handlers::podcasts::Episode {
                podcastid,
                podcastname,
                episodetitle,
                episodepubdate: pubdate.format("%Y-%m-%dT%H:%M:%S").to_string(),
                episodedescription,
                episodeartwork,
                episodeurl,
                episodeduration,
                listenduration: (listened > 0).then_some(listened),
                episodeid,
                completed: false,
                saved,
                queued,
                downloaded,
                is_youtube,
                is_video,
            }
        };
        dialect_match!(self, {
            pg(pool) => {
                let sql = InboxSql { mysql: false };
                let count_sql = format!("SELECT COUNT(*) FROM ({}) ids", sql.ids(user_id, filter));
                let total: i64 = q::query_scalar(sqlx::AssertSqlSafe(count_sql)).bind(cutoff).fetch_one(pool).await?;
                let rows = q::query(sqlx::AssertSqlSafe(sql.page(user_id, filter)))
                    .bind(cutoff)
                    .bind(limit)
                    .bind(offset)
                    .fetch_all(pool)
                    .await?;
                let mut out = Vec::with_capacity(rows.len());
                for row in rows {
                    out.push(episode(
                        row.try_get("podcastid")?,
                        row.try_get("podcastname")?,
                        row.try_get("episodetitle")?,
                        row.try_get("episodepubdate")?,
                        row.try_get("episodedescription")?,
                        row.try_get::<Option<String>, _>("episodeartwork")?.unwrap_or_default(),
                        row.try_get::<Option<String>, _>("episodeurl")?.unwrap_or_default(),
                        row.try_get("episodeduration")?,
                        row.try_get("episodeid")?,
                        row.try_get("is_youtube")?,
                        row.try_get("is_video")?,
                        row.try_get("saved")?,
                        row.try_get("queued")?,
                        row.try_get("downloaded")?,
                        row.try_get("listened")?,
                    ));
                }
                Ok((out, total))
            },
            mysql(pool) => {
                let sql = InboxSql { mysql: true };
                let count_sql = format!("SELECT COUNT(*) FROM ({}) ids", sql.ids(user_id, filter));
                let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(count_sql)).bind(cutoff).bind(cutoff).fetch_one(pool).await?;
                let rows = sqlx::query(sqlx::AssertSqlSafe(sql.page(user_id, filter)))
                    .bind(cutoff)
                    .bind(cutoff)
                    .bind(limit)
                    .bind(offset)
                    .fetch_all(pool)
                    .await?;
                let mut out = Vec::with_capacity(rows.len());
                for row in rows {
                    out.push(episode(
                        row.try_get("podcastid")?,
                        row.try_get("podcastname")?,
                        row.try_get("episodetitle")?,
                        row.try_get("episodepubdate")?,
                        row.try_get("episodedescription")?,
                        row.try_get::<Option<String>, _>("episodeartwork")?.unwrap_or_default(),
                        row.try_get::<Option<String>, _>("episodeurl")?.unwrap_or_default(),
                        row.try_get("episodeduration")?,
                        row.try_get("episodeid")?,
                        row.try_get::<i64, _>("is_youtube")? != 0,
                        row.try_get::<i64, _>("is_video")? != 0,
                        row.try_get::<i64, _>("saved")? != 0,
                        row.try_get::<i64, _>("queued")? != 0,
                        row.try_get::<i64, _>("downloaded")? != 0,
                        row.try_get::<i64, _>("listened")? as i32,
                    ));
                }
                Ok((out, total))
            },
        })
    }

    pub async fn inbox_count(&self, user_id: i32) -> AppResult<i64> {
        let cutoff = inbox_cutoff(self.get_inbox_days(user_id).await?);
        let filter = InboxFilter::default();
        Ok(dialect_match!(self, {
            pg(pool) => {
                let sql = format!("SELECT COUNT(*) FROM ({}) ids", InboxSql { mysql: false }.ids(user_id, &filter));
                q::query_scalar::<i64>(sqlx::AssertSqlSafe(sql)).bind(cutoff).fetch_one(pool).await?
            },
            mysql(pool) => {
                let sql = format!("SELECT COUNT(*) FROM ({}) ids", InboxSql { mysql: true }.ids(user_id, &filter));
                sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(sql)).bind(cutoff).bind(cutoff).fetch_one(pool).await?
            },
        }))
    }

    /// Which of these episodes are in the inbox.
    pub async fn inbox_contains(&self, user_id: i32, episodes: &[(i32, bool)]) -> AppResult<Vec<(i32, bool)>> {
        if episodes.is_empty() {
            return Ok(Vec::new());
        }
        let cutoff = inbox_cutoff(self.get_inbox_days(user_id).await?);
        let filter = InboxFilter { only: Some(episodes.to_vec()), ..Default::default() };
        Ok(dialect_match!(self, {
            pg(pool) => {
                let sql = InboxSql { mysql: false }.ids(user_id, &filter);
                let rows = q::query(sqlx::AssertSqlSafe(sql)).bind(cutoff).fetch_all(pool).await?;
                rows.iter()
                    .map(|r| Ok((r.try_get("episodeid")?, r.try_get("is_youtube")?)))
                    .collect::<Result<Vec<(i32, bool)>, sqlx::Error>>()?
            },
            mysql(pool) => {
                let sql = InboxSql { mysql: true }.ids(user_id, &filter);
                let rows = sqlx::query(sqlx::AssertSqlSafe(sql)).bind(cutoff).bind(cutoff).fetch_all(pool).await?;
                rows.iter()
                    .map(|r| Ok((r.try_get("episodeid")?, r.try_get::<i64, _>("is_youtube")? != 0)))
                    .collect::<Result<Vec<(i32, bool)>, sqlx::Error>>()?
            },
        }))
    }

    /// Put episodes in the inbox by hand, whatever their age and whether or not their podcast is
    /// followed. The inbox is for what is still to be heard, so a dismissed, hidden or finished one
    /// stops being that. One the user already added and that is still there keeps its place. Ids that
    /// aren't the user's are skipped; `None` when none of them are. Returns how many were added.
    pub async fn add_to_inbox(&self, user_id: i32, episodes: &[(i32, bool)]) -> AppResult<Option<u64>> {
        let mut owned = Vec::new();
        for youtube in [false, true] {
            let ids: std::collections::BTreeSet<i32> = episodes.iter().filter(|e| e.1 == youtube).map(|e| e.0).collect();
            let ids: Vec<i32> = ids.into_iter().collect();
            owned.extend(self.owned_episodes(user_id, &ids, youtube).await?.into_iter().map(|id| (id, youtube)));
        }
        if owned.is_empty() {
            return Ok(if episodes.is_empty() { Some(0) } else { None });
        }
        let kept: std::collections::HashSet<(i32, bool)> = {
            let there = self.inbox_contains(user_id, &owned).await?;
            self.added_by_hand(user_id, &there).await?.into_iter().collect()
        };
        let new: Vec<(i32, bool)> = owned.into_iter().filter(|e| !kept.contains(e)).collect();
        let now = chrono::Utc::now().naive_utc();
        for youtube in [false, true] {
            let ids: Vec<i32> = new.iter().filter(|e| e.1 == youtube).map(|e| e.0).collect();
            for chunk in ids.chunks(500) {
                for id in self.completed_among(user_id, chunk, youtube).await? {
                    self.uncomplete_episode(id, user_id, youtube, crate::services::sync::SyncOrigin::Pinepods, true).await?;
                }
                let items: Vec<_> = chunk.iter().map(|id| (*id, youtube)).collect();
                self.unhide_episodes(user_id, &items).await?;
                dialect_match!(self, {
                    pg(pool) => {
                        let sql = InboxSql { mysql: false }.add(user_id, youtube, chunk);
                        q::query(sqlx::AssertSqlSafe(sql)).bind(now).execute(pool).await?;
                    },
                    mysql(pool) => {
                        let sql = InboxSql { mysql: true }.add(user_id, youtube, chunk);
                        sqlx::query(sqlx::AssertSqlSafe(sql)).bind(now).execute(pool).await?;
                    },
                });
                self.restore_inbox_episodes(user_id, &items).await?;
            }
        }
        Ok(Some(new.len() as u64))
    }

    /// Which of these the user added by hand.
    async fn added_by_hand(&self, user_id: i32, episodes: &[(i32, bool)]) -> AppResult<Vec<(i32, bool)>> {
        let ids = id_list(episodes.iter().map(|e| &e.0));
        let rows: Vec<(i32, bool)> = dialect_match!(self, {
            pg(pool) => {
                let sql = format!(r#"SELECT episodeid, isyoutube FROM "InboxAdded" WHERE userid = $1 AND episodeid IN ({ids})"#);
                q::query_as(sqlx::AssertSqlSafe(sql)).bind(user_id).fetch_all(pool).await?
            },
            mysql(pool) => {
                let sql = format!("SELECT EpisodeID, IsYoutube FROM InboxAdded WHERE UserID = ? AND EpisodeID IN ({ids})");
                sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(user_id).fetch_all(pool).await?
            },
        });
        Ok(rows.into_iter().filter(|e| episodes.contains(e)).collect())
    }

    async fn completed_among(&self, user_id: i32, ids: &[i32], youtube: bool) -> AppResult<Vec<i32>> {
        let ids = id_list(ids);
        Ok(dialect_match!(self, {
            pg(pool) => {
                let sql = if youtube {
                    format!(r#"SELECT v.videoid FROM "YouTubeVideos" v JOIN "Podcasts" p ON p.podcastid = v.podcastid WHERE p.userid = $1 AND v.completed = TRUE AND v.videoid IN ({ids})"#)
                } else {
                    format!(r#"SELECT episodeid FROM "UserEpisodeState" WHERE userid = $1 AND completed = TRUE AND episodeid IN ({ids})"#)
                };
                q::query_scalar::<i32>(sqlx::AssertSqlSafe(sql)).bind(user_id).fetch_all(pool).await?
            },
            mysql(pool) => {
                let sql = if youtube {
                    format!("SELECT v.VideoID FROM YouTubeVideos v JOIN Podcasts p ON p.PodcastID = v.PodcastID WHERE p.UserID = ? AND v.Completed = 1 AND v.VideoID IN ({ids})")
                } else {
                    format!("SELECT EpisodeID FROM UserEpisodeState WHERE UserID = ? AND Completed = 1 AND EpisodeID IN ({ids})")
                };
                sqlx::query_scalar::<_, i32>(sqlx::AssertSqlSafe(sql)).bind(user_id).fetch_all(pool).await?
            },
        }))
    }

    /// Take episodes out of the inbox. Returns how many weren't dismissed already.
    pub async fn dismiss_inbox_episodes(&self, user_id: i32, episodes: &[(i32, bool)]) -> AppResult<u64> {
        if episodes.is_empty() {
            return Ok(0);
        }
        let mut added = 0;
        for chunk in episodes.chunks(500) {
            added += dialect_match!(self, {
                pg(pool) => {
                    let values = chunk
                        .iter()
                        .map(|(id, yt)| format!("({user_id}, {id}, {})", if *yt { "TRUE" } else { "FALSE" }))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let sql = format!(
                        r#"INSERT INTO "InboxDismissed" (userid, episodeid, isyoutube) VALUES {values}
                           ON CONFLICT (userid, episodeid, isyoutube) DO NOTHING"#
                    );
                    q::query(sqlx::AssertSqlSafe(sql)).execute(pool).await?.rows_affected()
                },
                mysql(pool) => {
                    let values = chunk
                        .iter()
                        .map(|(id, yt)| format!("({user_id}, {id}, {})", if *yt { 1 } else { 0 }))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let sql = format!("INSERT IGNORE INTO InboxDismissed (UserID, EpisodeID, IsYoutube) VALUES {values}");
                    sqlx::query(sqlx::AssertSqlSafe(sql)).execute(pool).await?.rows_affected()
                },
            });
        }
        Ok(added)
    }

    /// Put dismissed episodes back. They show again only if nothing else took them out.
    pub async fn restore_inbox_episodes(&self, user_id: i32, episodes: &[(i32, bool)]) -> AppResult<u64> {
        let mut removed = 0;
        for (id, yt) in episodes {
            removed += dialect_match!(self, {
                pg(pool) => {
                    q::query(r#"DELETE FROM "InboxDismissed" WHERE userid = $1 AND episodeid = $2 AND isyoutube = $3"#)
                        .bind(user_id).bind(*id).bind(*yt)
                        .execute(pool).await?.rows_affected()
                },
                mysql(pool) => {
                    sqlx::query("DELETE FROM InboxDismissed WHERE UserID = ? AND EpisodeID = ? AND IsYoutube = ?")
                        .bind(user_id).bind(*id).bind(*yt)
                        .execute(pool).await?.rows_affected()
                },
            });
        }
        Ok(removed)
    }

    /// Dismiss everything the filter covers (all of the inbox by default).
    pub async fn clear_inbox(&self, user_id: i32, filter: &InboxFilter) -> AppResult<u64> {
        let cutoff = inbox_cutoff(self.get_inbox_days(user_id).await?);
        Ok(dialect_match!(self, {
            pg(pool) => {
                let sql = format!(
                    r#"INSERT INTO "InboxDismissed" (userid, episodeid, isyoutube)
                       SELECT {user_id}, episodeid, is_youtube FROM ({}) ids WHERE TRUE
                       ON CONFLICT (userid, episodeid, isyoutube) DO NOTHING"#,
                    InboxSql { mysql: false }.ids(user_id, filter)
                );
                q::query(sqlx::AssertSqlSafe(sql)).bind(cutoff).execute(pool).await?.rows_affected()
            },
            mysql(pool) => {
                let sql = format!(
                    "INSERT IGNORE INTO InboxDismissed (UserID, EpisodeID, IsYoutube)
                     SELECT {user_id}, episodeid, is_youtube FROM ({}) ids",
                    InboxSql { mysql: true }.ids(user_id, filter)
                );
                sqlx::query(sqlx::AssertSqlSafe(sql)).bind(cutoff).bind(cutoff).execute(pool).await?.rows_affected()
            },
        }))
    }

    /// Drop dismissals too old for any inbox to reach, episodes added by hand that left the inbox
    /// for good, and label assignments on episodes the user no longer has.
    pub async fn prune_inbox_and_labels(&self) -> AppResult<u64> {
        let cutoff = (chrono::Utc::now() - chrono::Duration::days(INBOX_MAX_DAYS as i64 + 1)).naive_utc();
        // Undoing a dismissal has to find the episode for a while.
        let undoable = (chrono::Utc::now() - chrono::Duration::days(1)).naive_utc();
        Ok(dialect_match!(self, {
            pg(pool) => {
                let added = q::query(
                    r#"DELETE FROM "InboxAdded" WHERE
                         EXISTS (SELECT 1 FROM "InboxDismissed" d WHERE d.userid = "InboxAdded".userid AND d.episodeid = "InboxAdded".episodeid
                             AND d.isyoutube = "InboxAdded".isyoutube AND d.dismissedat < $1)
                      OR (isyoutube = FALSE AND EXISTS (SELECT 1 FROM "UserEpisodeState" s WHERE s.userid = "InboxAdded".userid
                             AND s.episodeid = "InboxAdded".episodeid AND (s.completed = TRUE OR s.hidden = TRUE)))
                      OR (isyoutube = FALSE AND NOT EXISTS (SELECT 1 FROM "Episodes" e JOIN "Podcasts" p ON p.feedid = e.feedid
                             WHERE e.episodeid = "InboxAdded".episodeid AND p.userid = "InboxAdded".userid))
                      OR (isyoutube = TRUE AND NOT EXISTS (SELECT 1 FROM "YouTubeVideos" v JOIN "Podcasts" p ON p.podcastid = v.podcastid
                             WHERE v.videoid = "InboxAdded".episodeid AND p.userid = "InboxAdded".userid
                               AND COALESCE(v.completed, FALSE) = FALSE AND v.hidden = FALSE))"#,
                ).bind(undoable).execute(pool).await?.rows_affected();
                let dismissed = q::query(r#"DELETE FROM "InboxDismissed" WHERE dismissedat < $1"#)
                    .bind(cutoff).execute(pool).await?.rows_affected();
                let labels = q::query(
                    r#"DELETE FROM "EpisodeLabelAssignments" WHERE
                         (isyoutube = FALSE AND NOT EXISTS (SELECT 1 FROM "Episodes" e JOIN "Podcasts" p ON p.feedid = e.feedid
                             WHERE e.episodeid = "EpisodeLabelAssignments".episodeid AND p.userid = "EpisodeLabelAssignments".userid))
                      OR (isyoutube = TRUE AND NOT EXISTS (SELECT 1 FROM "YouTubeVideos" v JOIN "Podcasts" p ON p.podcastid = v.podcastid
                             WHERE v.videoid = "EpisodeLabelAssignments".episodeid AND p.userid = "EpisodeLabelAssignments".userid))"#,
                ).execute(pool).await?.rows_affected();
                added + dismissed + labels
            },
            mysql(pool) => {
                let added = sqlx::query(
                    "DELETE a FROM InboxAdded a WHERE
                         EXISTS (SELECT 1 FROM InboxDismissed d WHERE d.UserID = a.UserID AND d.EpisodeID = a.EpisodeID
                             AND d.IsYoutube = a.IsYoutube AND d.DismissedAt < ?)
                      OR (a.IsYoutube = 0 AND EXISTS (SELECT 1 FROM UserEpisodeState s WHERE s.UserID = a.UserID
                             AND s.EpisodeID = a.EpisodeID AND (s.Completed = 1 OR s.Hidden = 1)))
                      OR (a.IsYoutube = 0 AND NOT EXISTS (SELECT 1 FROM Episodes e JOIN Podcasts p ON p.FeedID = e.FeedID
                             WHERE e.EpisodeID = a.EpisodeID AND p.UserID = a.UserID))
                      OR (a.IsYoutube = 1 AND NOT EXISTS (SELECT 1 FROM YouTubeVideos v JOIN Podcasts p ON p.PodcastID = v.PodcastID
                             WHERE v.VideoID = a.EpisodeID AND p.UserID = a.UserID
                               AND COALESCE(v.Completed, 0) = 0 AND v.Hidden = 0))",
                ).bind(undoable).execute(pool).await?.rows_affected();
                let dismissed = sqlx::query("DELETE FROM InboxDismissed WHERE DismissedAt < ?")
                    .bind(cutoff).execute(pool).await?.rows_affected();
                let labels = sqlx::query(
                    "DELETE la FROM EpisodeLabelAssignments la WHERE
                         (la.IsYoutube = 0 AND NOT EXISTS (SELECT 1 FROM Episodes e JOIN Podcasts p ON p.FeedID = e.FeedID
                             WHERE e.EpisodeID = la.EpisodeID AND p.UserID = la.UserID))
                      OR (la.IsYoutube = 1 AND NOT EXISTS (SELECT 1 FROM YouTubeVideos v JOIN Podcasts p ON p.PodcastID = v.PodcastID
                             WHERE v.VideoID = la.EpisodeID AND p.UserID = la.UserID))",
                ).execute(pool).await?.rows_affected();
                added + dismissed + labels
            },
        }))
    }

    // ---- Labels ----

    pub async fn get_episode_labels(&self, user_id: i32) -> AppResult<Vec<EpisodeLabel>> {
        dialect_match!(self, {
            pg(pool) => {
                let rows = q::query(
                    r#"SELECT l.labelid, l.name, l.color,
                              (SELECT COUNT(*) FROM "EpisodeLabelAssignments" a WHERE a.labelid = l.labelid) AS episode_count
                       FROM "EpisodeLabels" l WHERE l.userid = $1 ORDER BY LOWER(l.name)"#,
                ).bind(user_id).fetch_all(pool).await?;
                rows.iter()
                    .map(|r| Ok(EpisodeLabel {
                        label_id: r.try_get("labelid")?,
                        name: r.try_get("name")?,
                        color: r.try_get("color")?,
                        episode_count: r.try_get("episode_count")?,
                    }))
                    .collect()
            },
            mysql(pool) => {
                let rows = sqlx::query(
                    "SELECT l.LabelID, l.Name, l.Color,
                            (SELECT COUNT(*) FROM EpisodeLabelAssignments a WHERE a.LabelID = l.LabelID) AS episode_count
                     FROM EpisodeLabels l WHERE l.UserID = ? ORDER BY LOWER(l.Name)",
                ).bind(user_id).fetch_all(pool).await?;
                rows.iter()
                    .map(|r| Ok(EpisodeLabel {
                        label_id: r.try_get("LabelID")?,
                        name: r.try_get("Name")?,
                        color: r.try_get("Color")?,
                        episode_count: r.try_get("episode_count")?,
                    }))
                    .collect()
            },
        })
    }

    /// The user's label with this name, ignoring case.
    async fn label_named(&self, user_id: i32, name: &str) -> AppResult<Option<i32>> {
        Ok(dialect_match!(self, {
            pg(pool) => {
                q::query_scalar::<i32>(r#"SELECT labelid FROM "EpisodeLabels" WHERE userid = $1 AND LOWER(name) = LOWER($2)"#)
                    .bind(user_id).bind(name).fetch_optional(pool).await?
            },
            mysql(pool) => {
                sqlx::query_scalar::<_, i32>("SELECT LabelID FROM EpisodeLabels WHERE UserID = ? AND LOWER(Name) = LOWER(?)")
                    .bind(user_id).bind(name).fetch_optional(pool).await?
            },
        }))
    }

    /// Err(conflict) when the user already has a label with that name.
    pub async fn create_episode_label(&self, user_id: i32, name: &str, color: &str) -> AppResult<EpisodeLabel> {
        if self.label_named(user_id, name).await?.is_some() {
            return Err(AppError::conflict("A label with that name already exists"));
        }
        let label_id: i32 = dialect_match!(self, {
            pg(pool) => {
                q::query_scalar(r#"INSERT INTO "EpisodeLabels" (userid, name, color) VALUES ($1, $2, $3) RETURNING labelid"#)
                    .bind(user_id).bind(name).bind(color).fetch_one(pool).await?
            },
            mysql(pool) => {
                let res = sqlx::query("INSERT INTO EpisodeLabels (UserID, Name, Color) VALUES (?, ?, ?)")
                    .bind(user_id).bind(name).bind(color).execute(pool).await?;
                res.last_insert_id() as i32
            },
        });
        Ok(EpisodeLabel { label_id, name: name.to_string(), color: color.to_string(), episode_count: 0 })
    }

    /// False when the label isn't the user's.
    pub async fn update_episode_label(&self, user_id: i32, label_id: i32, name: &str, color: &str) -> AppResult<bool> {
        if !self.label_owned(user_id, label_id).await? {
            return Ok(false);
        }
        if let Some(other) = self.label_named(user_id, name).await? {
            if other != label_id {
                return Err(AppError::conflict("A label with that name already exists"));
            }
        }
        dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "EpisodeLabels" SET name = $1, color = $2 WHERE labelid = $3 AND userid = $4"#)
                    .bind(name).bind(color).bind(label_id).bind(user_id).execute(pool).await?;
            },
            mysql(pool) => {
                sqlx::query("UPDATE EpisodeLabels SET Name = ?, Color = ? WHERE LabelID = ? AND UserID = ?")
                    .bind(name).bind(color).bind(label_id).bind(user_id).execute(pool).await?;
            },
        });
        Ok(true)
    }

    /// False when the label isn't the user's. Its assignments go with it.
    pub async fn delete_episode_label(&self, user_id: i32, label_id: i32) -> AppResult<bool> {
        if !self.label_owned(user_id, label_id).await? {
            return Ok(false);
        }
        dialect_match!(self, {
            pg(pool) => {
                // Explicit: SQLite only follows ON DELETE CASCADE with foreign keys on.
                q::query(r#"DELETE FROM "EpisodeLabelAssignments" WHERE labelid = $1"#).bind(label_id).execute(pool).await?;
                q::query(r#"DELETE FROM "EpisodeLabels" WHERE labelid = $1 AND userid = $2"#)
                    .bind(label_id).bind(user_id).execute(pool).await?;
            },
            mysql(pool) => {
                sqlx::query("DELETE FROM EpisodeLabels WHERE LabelID = ? AND UserID = ?")
                    .bind(label_id).bind(user_id).execute(pool).await?;
            },
        });
        Ok(true)
    }

    pub async fn label_owned(&self, user_id: i32, label_id: i32) -> AppResult<bool> {
        Ok(dialect_match!(self, {
            pg(pool) => {
                q::query(r#"SELECT 1 FROM "EpisodeLabels" WHERE labelid = $1 AND userid = $2"#)
                    .bind(label_id).bind(user_id).fetch_optional(pool).await?.is_some()
            },
            mysql(pool) => {
                sqlx::query("SELECT 1 FROM EpisodeLabels WHERE LabelID = ? AND UserID = ?")
                    .bind(label_id).bind(user_id).fetch_optional(pool).await?.is_some()
            },
        }))
    }

    /// Every label on every episode of the user's.
    pub async fn get_label_assignments(&self, user_id: i32) -> AppResult<Vec<LabelAssignment>> {
        dialect_match!(self, {
            pg(pool) => {
                let rows = q::query(
                    r#"SELECT labelid, episodeid, isyoutube FROM "EpisodeLabelAssignments" WHERE userid = $1 ORDER BY assignedat"#,
                ).bind(user_id).fetch_all(pool).await?;
                rows.iter()
                    .map(|r| Ok(LabelAssignment {
                        label_id: r.try_get("labelid")?,
                        episode_id: r.try_get("episodeid")?,
                        is_youtube: r.try_get("isyoutube")?,
                    }))
                    .collect()
            },
            mysql(pool) => {
                let rows = sqlx::query(
                    "SELECT LabelID, EpisodeID, CAST(IsYoutube AS SIGNED) AS IsYoutube FROM EpisodeLabelAssignments WHERE UserID = ? ORDER BY AssignedAt",
                ).bind(user_id).fetch_all(pool).await?;
                rows.iter()
                    .map(|r| Ok(LabelAssignment {
                        label_id: r.try_get("LabelID")?,
                        episode_id: r.try_get("EpisodeID")?,
                        is_youtube: r.try_get::<i64, _>("IsYoutube")? != 0,
                    }))
                    .collect()
            },
        })
    }

    /// Put a label on episodes, or take it off. The caller checks the label and episodes are
    /// the user's. Returns how many changed.
    pub async fn set_label_on_episodes(&self, user_id: i32, label_id: i32, episodes: &[(i32, bool)], assigned: bool) -> AppResult<u64> {
        let mut changed = 0;
        for (id, yt) in episodes {
            changed += dialect_match!(self, {
                pg(pool) => {
                    let sql = if assigned {
                        r#"INSERT INTO "EpisodeLabelAssignments" (labelid, userid, episodeid, isyoutube) VALUES ($1, $2, $3, $4)
                           ON CONFLICT (labelid, episodeid, isyoutube) DO NOTHING"#
                    } else {
                        r#"DELETE FROM "EpisodeLabelAssignments" WHERE labelid = $1 AND userid = $2 AND episodeid = $3 AND isyoutube = $4"#
                    };
                    q::query(sql).bind(label_id).bind(user_id).bind(*id).bind(*yt).execute(pool).await?.rows_affected()
                },
                mysql(pool) => {
                    let sql = if assigned {
                        "INSERT IGNORE INTO EpisodeLabelAssignments (LabelID, UserID, EpisodeID, IsYoutube) VALUES (?, ?, ?, ?)"
                    } else {
                        "DELETE FROM EpisodeLabelAssignments WHERE LabelID = ? AND UserID = ? AND EpisodeID = ? AND IsYoutube = ?"
                    };
                    sqlx::query(sql).bind(label_id).bind(user_id).bind(*id).bind(*yt).execute(pool).await?.rows_affected()
                },
            });
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_ids_parse_leniently() {
        assert_eq!(parse_label_ids(Some("[3, 4]")), vec![3, 4]);
        assert!(parse_label_ids(Some("null")).is_empty());
        assert!(parse_label_ids(Some("garbage")).is_empty());
        assert!(parse_label_ids(None).is_empty());
    }

    #[test]
    fn mysql_inbox_sql_has_no_pg_markers() {
        let sql = InboxSql { mysql: true }.page(7, &InboxFilter { label_id: Some(2), ..Default::default() });
        assert!(!sql.contains("$1") && !sql.contains('"'));
        assert_eq!(sql.matches('?').count(), 4);
        let sql = InboxSql { mysql: true }.add(7, false, &[1, 2]);
        assert!(!sql.contains("$1") && !sql.contains('"'));
        assert_eq!(sql.matches('?').count(), 1);
    }
}
