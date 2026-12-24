//! Listening notes: a user's private marks (a moment), highlights (a stretch) and notes on an
//! episode, video or podcast as a whole.
//!
//! A note keeps the names, artwork, feed and GUID its item had, so it outlives the subscription
//! and the episode. When the podcast comes back under new ids, [`DatabasePool::relink_notes`]
//! points its notes at them.

use super::*;
use chrono::NaiveDateTime;

/// Longest note text, in characters.
pub const NOTE_MAX_CHARS: usize = 10_000;
/// Notes on one page of a list.
pub const NOTES_MAX_PAGE: i64 = 500;

/// What a note is attached to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum NoteItem {
    Episode,
    Video,
    Podcast,
}

impl NoteItem {
    fn code(self) -> i16 {
        match self {
            Self::Episode => 0,
            Self::Video => 1,
            Self::Podcast => 2,
        }
    }

    fn from_code(code: i16) -> Self {
        match code {
            1 => Self::Video,
            2 => Self::Podcast,
            _ => Self::Episode,
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct ListeningNote {
    pub note_id: i32,
    /// The id the app that made the note gave it.
    pub client_id: String,
    pub item: NoteItem,
    /// The episode or video, or null for a note on a podcast. Only usable while `available`.
    pub episode_id: Option<i32>,
    pub podcast_id: Option<i32>,
    /// Seconds into the episode; null for a note on the whole episode or podcast.
    pub start: Option<f64>,
    /// Where a highlight ends; null for a single moment.
    pub end: Option<f64>,
    pub text: String,
    /// The episode's (or video's) title; null for a note on a podcast.
    pub episode_title: Option<String>,
    pub podcast_name: String,
    pub artwork: Option<String>,
    /// Release date, `YYYY-MM-DDTHH:MM:SS`.
    pub pub_date: Option<String>,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds.
    pub updated_at: i64,
    /// The episode or podcast is still in the user's library, so it can be opened and played.
    pub available: bool,
    /// The words of the transcript around the mark or in the highlight, when asked for.
    pub transcript: Option<String>,
}

/// A note to add. The item must be the user's.
#[derive(Debug, Clone)]
pub struct NewNote {
    pub client_id: String,
    pub item: NoteItem,
    pub item_id: i32,
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub text: String,
    pub created_at: NaiveDateTime,
}

/// Which notes a list covers.
#[derive(Debug, Clone, Default)]
pub struct NoteFilter {
    pub item: Option<NoteItem>,
    /// An episode or video (with `item`), or a podcast when `item` is `Podcast`.
    pub item_id: Option<i32>,
    /// Notes on this podcast and on its episodes.
    pub podcast_id: Option<i32>,
    /// Appears in the note, the title or the podcast's name.
    pub search: Option<String>,
}

/// `%text%` for a LIKE with `ESCAPE '!'`.
fn like_pattern(text: &str) -> String {
    let mut out = String::from("%");
    for c in text.chars() {
        if matches!(c, '%' | '_' | '!') {
            out.push('!');
        }
        out.push(c);
    }
    out.push('%');
    out
}

/// Table names and placeholders for one dialect. Column names are the same lowercase in both.
struct Sql {
    mysql: bool,
}

impl Sql {
    fn t(&self, name: &str) -> String {
        if self.mysql { name.to_string() } else { format!("\"{name}\"") }
    }

    /// True while note `n`'s item is in its user's library.
    fn available(&self) -> String {
        let (e, p, v) = (self.t("Episodes"), self.t("Podcasts"), self.t("YouTubeVideos"));
        format!(
            "CASE n.itemkind
                WHEN 0 THEN EXISTS (SELECT 1 FROM {e} ae JOIN {p} ap ON ap.feedid = ae.feedid WHERE ae.episodeid = n.itemid AND ap.userid = n.userid)
                WHEN 1 THEN EXISTS (SELECT 1 FROM {v} av JOIN {p} ap ON ap.podcastid = av.podcastid WHERE av.videoid = n.itemid AND ap.userid = n.userid)
                ELSE EXISTS (SELECT 1 FROM {p} ap WHERE ap.podcastid = n.itemid AND ap.userid = n.userid)
             END"
        )
    }

    /// `where_sql` starts with the user's placeholder. `page` adds LIMIT and OFFSET placeholders.
    fn list(&self, where_sql: &str, page: &str) -> String {
        format!(
            "SELECT n.noteid, n.clientid, n.itemkind, n.itemid, n.starttime, n.endtime, n.notetext, n.podcastid, n.podcastname,
                    n.itemtitle, n.artwork, n.pubdate, n.createdat, n.updatedat,
                    CASE WHEN {available} THEN 1 ELSE 0 END AS available,
                    MAX(n.createdat) OVER (PARTITION BY n.itemkind, n.itemid) AS latest,
                    COUNT(*) OVER () AS total
             FROM {notes} n WHERE {where_sql}
             ORDER BY latest DESC, n.itemkind, n.itemid, CASE WHEN n.starttime IS NULL THEN 0 ELSE 1 END, n.starttime, n.noteid
             {page}",
            available = self.available(),
            notes = self.t("ListeningNotes"),
        )
    }

    /// Notes of a user whose item is gone, with the item of the same feed and GUID that is there.
    fn relink(&self, item: NoteItem, user: &str) -> String {
        let (n, e, p, v) = (self.t("ListeningNotes"), self.t("Episodes"), self.t("Podcasts"), self.t("YouTubeVideos"));
        let available = self.available();
        match item {
            NoteItem::Episode => format!(
                "SELECT n.noteid AS noteid, MIN(e.episodeid) AS itemid, MIN(p.podcastid) AS podcastid
                 FROM {n} n JOIN {p} p ON p.userid = n.userid AND p.feedurl = n.feedurl
                 JOIN {e} e ON e.feedid = p.feedid AND COALESCE(NULLIF(e.episodeguid, ''), e.episodeurl) = n.itemguid
                 WHERE n.userid = {user} AND n.itemkind = 0 AND NOT ({available}) GROUP BY n.noteid"
            ),
            NoteItem::Video => format!(
                "SELECT n.noteid AS noteid, MIN(v.videoid) AS itemid, MIN(p.podcastid) AS podcastid
                 FROM {n} n JOIN {p} p ON p.userid = n.userid AND p.feedurl = n.feedurl
                 JOIN {v} v ON v.podcastid = p.podcastid AND v.youtubevideoid = n.itemguid
                 WHERE n.userid = {user} AND n.itemkind = 1 AND NOT ({available}) GROUP BY n.noteid"
            ),
            NoteItem::Podcast => format!(
                "SELECT n.noteid AS noteid, MIN(p.podcastid) AS itemid, MIN(p.podcastid) AS podcastid
                 FROM {n} n JOIN {p} p ON p.userid = n.userid AND p.feedurl = n.feedurl
                 WHERE n.userid = {user} AND n.itemkind = 2 AND NOT ({available}) GROUP BY n.noteid"
            ),
        }
    }

    /// Insert a note with its item's details; placeholders in the order of the INSERT's own
    /// values, then item id and user id. Nothing is inserted when the item isn't the user's.
    fn insert(&self, item: NoteItem) -> String {
        let (n, e, p, v) = (self.t("ListeningNotes"), self.t("Episodes"), self.t("Podcasts"), self.t("YouTubeVideos"));
        // 1 user, 2 client id, 3 item id, 4 start, 5 end, 6 text, 7 created, 8 updated, 9 item id, 10 user
        let ph = |i: usize| if self.mysql { "?".to_string() } else { format!("${i}") };
        let (details, from) = match item {
            NoteItem::Episode => (
                "p.podcastid, p.podcastname, p.feedurl, e.episodetitle, COALESCE(NULLIF(e.episodeguid, ''), e.episodeurl), COALESCE(NULLIF(e.episodeartwork, ''), p.artworkurl), e.episodepubdate",
                format!("{e} e JOIN {p} p ON p.feedid = e.feedid WHERE e.episodeid = {} AND p.userid = {}", ph(9), ph(10)),
            ),
            NoteItem::Video => (
                "p.podcastid, p.podcastname, p.feedurl, v.videotitle, v.youtubevideoid, COALESCE(NULLIF(v.thumbnailurl, ''), p.artworkurl), v.publishedat",
                format!("{v} v JOIN {p} p ON p.podcastid = v.podcastid WHERE v.videoid = {} AND p.userid = {}", ph(9), ph(10)),
            ),
            NoteItem::Podcast => (
                "p.podcastid, p.podcastname, p.feedurl, NULL, NULL, p.artworkurl, NULL",
                format!("{p} p WHERE p.podcastid = {} AND p.userid = {}", ph(9), ph(10)),
            ),
        };
        format!(
            "INSERT {ignore} INTO {n} (userid, clientid, itemkind, itemid, starttime, endtime, notetext, createdat, updatedat,
                                       podcastid, podcastname, feedurl, itemtitle, itemguid, artwork, pubdate)
             SELECT {p1}, {p2}, {kind}, {p3}, {p4}, {p5}, {p6}, {p7}, {p8}, {details}
             FROM {from} ORDER BY p.podcastid LIMIT 1 {conflict}",
            ignore = if self.mysql { "IGNORE" } else { "" },
            conflict = if self.mysql { "" } else { "ON CONFLICT (userid, clientid) DO NOTHING" },
            kind = item.code(),
            p1 = ph(1),
            p2 = ph(2),
            p3 = ph(3),
            p4 = ph(4),
            p5 = ph(5),
            p6 = ph(6),
            p7 = ph(7),
            p8 = ph(8),
        )
    }
}

macro_rules! read_note {
    ($r:expr) => {{
        let r = $r;
        let item = NoteItem::from_code(r.try_get::<i16, _>("itemkind")?);
        let item_id: i32 = r.try_get("itemid")?;
        ListeningNote {
            note_id: r.try_get("noteid")?,
            client_id: r.try_get("clientid")?,
            item,
            episode_id: (item != NoteItem::Podcast).then_some(item_id),
            podcast_id: r.try_get("podcastid")?,
            start: r.try_get("starttime")?,
            end: r.try_get("endtime")?,
            text: r.try_get::<Option<String>, _>("notetext")?.unwrap_or_default(),
            episode_title: r.try_get("itemtitle")?,
            podcast_name: r.try_get::<Option<String>, _>("podcastname")?.unwrap_or_default(),
            artwork: r.try_get("artwork")?,
            pub_date: r
                .try_get::<Option<NaiveDateTime>, _>("pubdate")?
                .map(|d| d.format("%Y-%m-%dT%H:%M:%S").to_string()),
            created_at: r.try_get::<NaiveDateTime, _>("createdat")?.and_utc().timestamp(),
            updated_at: r.try_get::<NaiveDateTime, _>("updatedat")?.and_utc().timestamp(),
            available: false,
            transcript: None,
        }
    }};
}

impl DatabasePool {
    /// One page of the user's notes, and how many there are in all. Items with the newest note
    /// come first, each item's notes together: whole-item notes, then by time.
    pub async fn list_notes(&self, user_id: i32, filter: &NoteFilter, limit: i64, offset: i64) -> AppResult<(Vec<ListeningNote>, i64)> {
        let sql = Sql { mysql: matches!(self, DatabasePool::MySQL(_)) };
        let search = filter.search.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(like_pattern);
        let user_ph = if sql.mysql { "?" } else { "$1" };
        let mut conditions = vec![format!("n.userid = {user_ph}")];
        if let Some(item) = filter.item {
            conditions.push(format!("n.itemkind = {}", item.code()));
        }
        if let Some(id) = filter.item_id {
            conditions.push(format!("n.itemid = {id}"));
        }
        if let Some(id) = filter.podcast_id {
            conditions.push(format!("n.podcastid = {id}"));
        }
        if search.is_some() {
            let ph = if sql.mysql { "?" } else { "$2" };
            let field = |f: &str| format!("LOWER(COALESCE(n.{f}, '')) LIKE LOWER({ph}) ESCAPE '!'");
            conditions.push(format!("({} OR {} OR {})", field("notetext"), field("itemtitle"), field("podcastname")));
        }
        let query = sqlx::AssertSqlSafe(sql.list(&conditions.join(" AND "), &format!("LIMIT {} OFFSET {}", limit.max(0), offset.max(0))));
        let mut total = 0;
        let mut notes = Vec::new();
        dialect_match!(self, {
            pg(pool) => {
                let mut query = q::query(query).bind(user_id);
                if let Some(s) = search {
                    query = query.bind(s);
                }
                for r in query.fetch_all(pool).await? {
                    total = r.try_get("total")?;
                    notes.push(ListeningNote { available: r.try_get::<i32, _>("available")? != 0, ..read_note!(&r) });
                }
            },
            mysql(pool) => {
                let mut query = sqlx::query(query).bind(user_id);
                if let Some(s) = search {
                    query = query.bind(s.clone()).bind(s.clone()).bind(s);
                }
                for r in query.fetch_all(pool).await? {
                    total = r.try_get("total")?;
                    notes.push(ListeningNote { available: r.try_get::<i64, _>("available")? != 0, ..read_note!(&r) });
                }
            },
        });
        Ok((notes, total))
    }

    async fn note_where(&self, user_id: i32, column: &str, value: &str) -> AppResult<Option<ListeningNote>> {
        let sql = Sql { mysql: matches!(self, DatabasePool::MySQL(_)) };
        let (user_ph, value_ph) = if sql.mysql { ("?", "?") } else { ("$1", "$2") };
        // MySQL can't CAST to TEXT, but compares a number column with a string as numbers.
        let column = if !sql.mysql && column == "noteid" { "CAST(n.noteid AS TEXT)".to_string() } else { format!("n.{column}") };
        let query = sqlx::AssertSqlSafe(sql.list(&format!("n.userid = {user_ph} AND {column} = {value_ph}"), "LIMIT 1"));
        dialect_match!(self, {
            pg(pool) => {
                let row = q::query(query).bind(user_id).bind(value.to_string()).fetch_optional(pool).await?;
                row.map(|r| Ok(ListeningNote { available: r.try_get::<i32, _>("available")? != 0, ..read_note!(&r) })).transpose()
            },
            mysql(pool) => {
                let row = sqlx::query(query).bind(user_id).bind(value.to_string()).fetch_optional(pool).await?;
                row.map(|r| Ok(ListeningNote { available: r.try_get::<i64, _>("available")? != 0, ..read_note!(&r) })).transpose()
            },
        })
    }

    /// One of the user's notes, or None when there's none with that id.
    pub async fn get_note(&self, user_id: i32, note_id: i32) -> AppResult<Option<ListeningNote>> {
        self.note_where(user_id, "noteid", &note_id.to_string()).await
    }

    /// Add a note, or return the one already stored under its client id. None when the episode
    /// or podcast isn't the user's.
    pub async fn add_note(&self, user_id: i32, note: &NewNote) -> AppResult<Option<ListeningNote>> {
        let sql = sqlx::AssertSqlSafe(Sql { mysql: matches!(self, DatabasePool::MySQL(_)) }.insert(note.item));
        dialect_match!(self, {
            pg(pool) => {
                q::query(sql)
                    .bind(user_id)
                    .bind(note.client_id.clone())
                    .bind(note.item_id)
                    .bind(note.start)
                    .bind(note.end)
                    .bind(note.text.clone())
                    .bind(note.created_at)
                    .bind(note.created_at)
                    .bind(note.item_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
            mysql(pool) => {
                sqlx::query(sql)
                    .bind(user_id)
                    .bind(note.client_id.clone())
                    .bind(note.item_id)
                    .bind(note.start)
                    .bind(note.end)
                    .bind(note.text.clone())
                    .bind(note.created_at)
                    .bind(note.created_at)
                    .bind(note.item_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?;
            },
        });
        self.note_where(user_id, "clientid", &note.client_id).await
    }

    /// Replace a note's times and text. False when it isn't one of the user's.
    pub async fn update_note(&self, user_id: i32, note_id: i32, start: Option<f64>, end: Option<f64>, text: &str) -> AppResult<bool> {
        let now = chrono::Utc::now().naive_utc();
        let changed = dialect_match!(self, {
            pg(pool) => {
                q::query(r#"UPDATE "ListeningNotes" SET starttime = $1, endtime = $2, notetext = $3, updatedat = $4 WHERE noteid = $5 AND userid = $6"#)
                    .bind(start)
                    .bind(end)
                    .bind(text.to_string())
                    .bind(now)
                    .bind(note_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?
                    .rows_affected()
            },
            mysql(pool) => {
                sqlx::query("UPDATE ListeningNotes SET StartTime = ?, EndTime = ?, NoteText = ?, UpdatedAt = ? WHERE NoteID = ? AND UserID = ?")
                    .bind(start)
                    .bind(end)
                    .bind(text)
                    .bind(now)
                    .bind(note_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?
                    .rows_affected()
            },
        });
        Ok(changed > 0)
    }

    /// Delete one of the user's notes. False when there was none.
    pub async fn delete_note(&self, user_id: i32, note_id: i32) -> AppResult<bool> {
        let deleted = dialect_match!(self, {
            pg(pool) => {
                q::query(r#"DELETE FROM "ListeningNotes" WHERE noteid = $1 AND userid = $2"#)
                    .bind(note_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?
                    .rows_affected()
            },
            mysql(pool) => {
                sqlx::query("DELETE FROM ListeningNotes WHERE NoteID = ? AND UserID = ?")
                    .bind(note_id)
                    .bind(user_id)
                    .execute(pool)
                    .await?
                    .rows_affected()
            },
        });
        Ok(deleted > 0)
    }

    /// Point notes whose episode or podcast is gone at the one that replaced it, after the user
    /// removed a podcast and added it again.
    pub async fn relink_notes(&self, user_id: i32) -> AppResult<()> {
        let sql = Sql { mysql: matches!(self, DatabasePool::MySQL(_)) };
        for item in [NoteItem::Episode, NoteItem::Video, NoteItem::Podcast] {
            let find = sqlx::AssertSqlSafe(sql.relink(item, if sql.mysql { "?" } else { "$1" }));
            dialect_match!(self, {
                pg(pool) => {
                    for (note, id, podcast) in q::query_as::<(i32, i32, i32)>(find).bind(user_id).fetch_all(pool).await? {
                        q::query(r#"UPDATE "ListeningNotes" SET itemid = $1, podcastid = $2 WHERE noteid = $3"#)
                            .bind(id)
                            .bind(podcast)
                            .bind(note)
                            .execute(pool)
                            .await?;
                    }
                },
                mysql(pool) => {
                    for (note, id, podcast) in sqlx::query_as::<_, (i32, i32, i32)>(find).bind(user_id).fetch_all(pool).await? {
                        sqlx::query("UPDATE ListeningNotes SET ItemID = ?, PodcastID = ? WHERE NoteID = ?")
                            .bind(id)
                            .bind(podcast)
                            .bind(note)
                            .execute(pool)
                            .await?;
                    }
                },
            });
        }
        Ok(())
    }

    /// The timed segments (JSON) of an episode's or video's finished transcript, the generated
    /// one if there is one. One that another user uploaded is theirs alone.
    pub async fn transcript_segments(&self, user_id: i32, item_id: i32, is_youtube: bool) -> AppResult<Option<String>> {
        let column = if is_youtube { "videoid" } else { "episodeid" };
        let rest = "AND status = 'complete' AND segments IS NOT NULL ORDER BY CASE WHEN source = 'generated' THEN 0 ELSE 1 END, transcriptid DESC LIMIT 1";
        Ok(dialect_match!(self, {
            pg(pool) => {
                q::query_scalar::<Option<String>>(sqlx::AssertSqlSafe(format!(
                    r#"SELECT segments::text FROM "EpisodeTranscripts" WHERE {column} = $1 AND (userid IS NULL OR userid = $2) {rest}"#
                )))
                .bind(item_id)
                .bind(user_id)
                .fetch_optional(pool)
                .await?
            },
            mysql(pool) => {
                sqlx::query_scalar::<_, Option<String>>(sqlx::AssertSqlSafe(format!(
                    "SELECT CAST(segments AS CHAR) FROM EpisodeTranscripts WHERE {column} = ? AND (userid IS NULL OR userid = ?) {rest}"
                )))
                .bind(item_id)
                .bind(user_id)
                .fetch_optional(pool)
                .await?
            },
        })
        .flatten())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn like_patterns_match_literally() {
        assert_eq!(like_pattern("50%_off!"), "%50!%!_off!!%");
    }

    #[test]
    fn mysql_sql_has_no_pg_markers() {
        let sql = Sql { mysql: true };
        for item in [NoteItem::Episode, NoteItem::Video, NoteItem::Podcast] {
            assert_eq!(NoteItem::from_code(item.code()), item);
            let insert = sql.insert(item);
            assert!(!insert.contains('$') && !insert.contains('"'), "{insert}");
            assert_eq!(insert.matches('?').count(), 10);
            assert!(!sql.relink(item, "?").contains('"'));
        }
    }
}
