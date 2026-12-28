//! Questions asked about transcripts, episode summaries, chapters, and the transcripts they are
//! made from.
//! Every read of a transcript goes through [`READABLE`]: episodes of the user's own podcasts, and
//! of uploaded transcripts only the user's.

use chrono::NaiveDateTime;

use super::DatabasePool;
use crate::error::AppResult;
use crate::services::ask::passages::Term;
use crate::services::ask::recap::RecapMode;
use crate::services::people::sql::{execute, fetch_all, fetch_optional};

/// What a question or a search covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskScope {
    /// Every podcast the user follows.
    Library,
    Podcast(i32),
    Episode(i32),
}

/// A transcript the user may read, without its text.
#[derive(Debug, Clone)]
pub struct ReadableTranscript {
    pub transcript_id: i32,
    pub episode_id: i32,
    pub podcast_id: i32,
    /// `generated`, `feed` or `upload`.
    pub source: String,
    pub title: String,
    pub podcast: String,
    /// `YYYY-MM-DD`, empty when unknown.
    pub date: String,
    /// Changes whenever the transcript does.
    pub version: String,
}

pub struct LastPlayed {
    pub seconds_ago: i64,
    /// Of the episode, 0 when unknown.
    pub duration: i32,
    pub completed: bool,
}

/// The user must have the podcast (a feed is only shared by those with its credentials), and an
/// uploaded transcript must be their own. Binds the user twice, as `$1` and `$2`.
const READABLE: &str = r#"FROM "EpisodeTranscripts" t
    JOIN "Episodes" e ON e.episodeid = t.episodeid
    JOIN "Podcasts" p ON p.feedid = e.feedid
    WHERE p.userid = $1 AND (t.userid IS NULL OR t.userid = $2)
      AND t.status = 'complete' AND t.transcripttext IS NOT NULL"#;

pub struct NewQuestion<'a> {
    pub user_id: i32,
    /// The conversation it continues.
    pub thread_id: Option<i32>,
    pub scope: AskScope,
    pub question: &'a str,
}

#[derive(Debug, Clone)]
pub struct StoredQuestion {
    pub ask_id: i32,
    pub thread_id: i32,
    pub podcast_id: Option<i32>,
    pub episode_id: Option<i32>,
    pub question: String,
    pub status: String,
    pub error_code: Option<String>,
    pub answer: Option<String>,
    pub created_at: i64,
}

/// A conversation in the history.
#[derive(Debug, Clone)]
pub struct StoredThread {
    pub thread_id: i32,
    pub question: String,
    pub questions: i64,
    pub podcast_id: Option<i32>,
    pub episode_id: Option<i32>,
    pub created_at: i64,
}

/// An episode as the ask pages show and play it.
#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct AskEpisode {
    pub episode_id: i32,
    pub podcast_id: i32,
    pub title: String,
    pub podcast: String,
    pub artwork: String,
    pub audio_url: String,
    /// Seconds.
    pub duration: i64,
    /// `YYYY-MM-DDTHH:MM:SS`, empty when unknown.
    pub published: String,
    /// The server has a copy for you to play; a transcript made here fits that one.
    pub downloaded: bool,
}

const QUESTION_COLUMNS: &str = "askid, threadid, podcastid, episodeid, question, status, errorcode, answer, createdat";

macro_rules! read_question {
    ($r:expr) => {
        StoredQuestion {
            ask_id: $r.int("askid")? as i32,
            thread_id: $r.int("threadid")? as i32,
            podcast_id: $r.opt_int("podcastid")?.map(|v| v as i32),
            episode_id: $r.opt_int("episodeid")?.map(|v| v as i32),
            question: $r.str("question")?,
            status: $r.str("status")?,
            error_code: $r.opt_str("errorcode")?,
            answer: $r.opt_str("answer")?,
            created_at: $r.ts("createdat")?.map(|t| t.and_utc().timestamp()).unwrap_or_default(),
        }
    };
}

fn id_list(ids: &[i32]) -> String {
    ids.iter().map(i32::to_string).collect::<Vec<_>>().join(", ")
}

impl DatabasePool {
    /// Restricts [`READABLE`] to `scope`. Ids are integers, so formatting them in is safe.
    async fn ask_scope_sql(&self, scope: AskScope) -> AppResult<String> {
        Ok(match scope {
            AskScope::Library => " AND p.subscribed = TRUE".to_string(),
            AskScope::Episode(id) => format!(" AND e.episodeid = {id}"),
            AskScope::Podcast(id) => {
                let mut ids = self.get_merged_podcast_ids(id).await?;
                ids.push(id);
                format!(" AND p.podcastid IN ({})", id_list(&ids))
            }
        })
    }

    /// The transcripts of `scope` the user may read, one per episode, newest episodes first. An
    /// episode with several uses the generated one, whose times fit the server's audio, then the
    /// user's own, then the feed's.
    pub async fn readable_transcripts(&self, user_id: i32, scope: AskScope) -> AppResult<Vec<ReadableTranscript>> {
        let filter = self.ask_scope_sql(scope).await?;
        let rows = fetch_all!(
            self,
            format!(
                r#"SELECT t.transcriptid AS transcriptid, t.episodeid AS episodeid, p.podcastid AS podcastid, t.source AS source,
                          e.episodetitle AS episodetitle, p.podcastname AS podcastname, e.episodepubdate AS episodepubdate,
                          t.createdat AS createdat
                   {READABLE}{filter}
                   ORDER BY e.episodepubdate DESC, e.episodeid DESC,
                            CASE WHEN t.source = 'generated' THEN 0 WHEN t.source = 'upload' THEN 1 ELSE 2 END, t.transcriptid DESC"#
            ),
            [user_id, user_id],
            |r| ReadableTranscript {
                version: format!(
                    "{}:{}",
                    r.int("transcriptid")?,
                    r.ts("createdat")?.map(|t| t.and_utc().timestamp()).unwrap_or_default()
                ),
                transcript_id: r.int("transcriptid")? as i32,
                episode_id: r.int("episodeid")? as i32,
                podcast_id: r.int("podcastid")? as i32,
                source: r.str("source")?,
                title: r.str("episodetitle")?,
                podcast: r.str("podcastname")?,
                date: r.ts("episodepubdate")?.map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default(),
            }
        );
        let mut seen = std::collections::HashSet::new();
        Ok(rows.into_iter().filter(|t| seen.insert(t.episode_id)).collect())
    }

    /// Ids of the transcripts of `scope` the user may read that have every word of `term`.
    /// PostgreSQL and MariaDB/MySQL use their full-text index where it can find the words.
    pub async fn transcripts_with_term(&self, user_id: i32, scope: AskScope, term: &Term) -> AppResult<Vec<i32>> {
        let filter = self.ask_scope_sql(scope).await?;
        let mut binds: Vec<String> = Vec::new();
        let mut conditions: Vec<String> = Vec::new();
        let mut next = |value: String| {
            binds.push(value);
            format!("${}", binds.len() + 2)
        };
        match self {
            DatabasePool::Postgres(_) if term.unspaced() => {
                for w in &term.words {
                    conditions.push(format!("strpos(t.transcripttext, {}) > 0", next(w.clone())));
                }
            }
            DatabasePool::Postgres(_) => {
                let query = term.words.iter().map(|w| format!("'{w}':*")).collect::<Vec<_>>().join(" & ");
                conditions.push(super::transcripts::postgres_text_match(&format!("to_tsquery('simple', {})", next(query))));
            }
            DatabasePool::Sqlite(_) => {
                for w in &term.words {
                    let plain = format!("instr(lower(t.transcripttext), {}) > 0", next(w.clone()));
                    // SQLite's lower() leaves letters outside ASCII alone.
                    if let (Some(rest), true) = (w.strip_prefix('i'), w.is_ascii()) {
                        conditions.push(format!("({plain} OR instr(t.transcripttext, {}) > 0)", next(format!("İ{rest}"))));
                    } else if w.is_ascii() || term.unspaced() {
                        conditions.push(plain);
                    } else {
                        let mut chars = w.chars();
                        let capital: String = chars.next().into_iter().flat_map(char::to_uppercase).chain(chars).collect();
                        conditions.push(format!("({plain} OR instr(t.transcripttext, {}) > 0)", next(capital)));
                    }
                }
            }
            DatabasePool::MySQL(_) => {
                for w in &term.words {
                    // The index holds neither words under three characters nor unspaced scripts.
                    conditions.push(if term.unspaced() {
                        format!("LOCATE({}, t.transcripttext) > 0", next(w.clone()))
                    } else if w.chars().count() < 3 {
                        format!("t.transcripttext REGEXP {}", next(format!("\\b{w}")))
                    } else {
                        format!("MATCH(t.transcripttext) AGAINST ({} IN BOOLEAN MODE)", next(format!("{w}*")))
                    });
                }
            }
        }
        let sql = format!("SELECT t.transcriptid AS transcriptid {READABLE}{filter} AND {}", conditions.join(" AND "));
        use crate::services::people::sql::Bind;
        let binds: Vec<Bind> =
            [Bind::Int(user_id), Bind::Int(user_id)].into_iter().chain(binds.into_iter().map(|b| Bind::Text(Some(b)))).collect();
        Ok(fetch_all!(self, sql, dyn binds, |r| r.int("transcriptid")? as i32))
    }

    /// A transcript's text and timed segments, if the user may (still) read it.
    pub async fn readable_transcript_text(&self, user_id: i32, transcript_id: i32) -> AppResult<Option<(Option<String>, Option<String>)>> {
        let segments = match self {
            DatabasePool::MySQL(_) => "CAST(t.segments AS CHAR)",
            _ => "t.segments::text",
        };
        Ok(fetch_optional!(
            self,
            format!("SELECT t.transcripttext AS transcripttext, {segments} AS segmentstext {READABLE} AND t.transcriptid = $3"),
            [user_id, user_id, transcript_id],
            |r| (r.opt_str("transcripttext")?, r.opt_str("segmentstext")?)
        ))
    }

    /// Those of `ids` that are episodes of the user's podcasts.
    pub async fn ask_episodes(&self, user_id: i32, ids: &[i32]) -> AppResult<Vec<AskEpisode>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        Ok(fetch_all!(
            self,
            format!(
                r#"SELECT e.episodeid AS episodeid, p.podcastid AS podcastid, e.episodetitle AS episodetitle,
                          p.podcastname AS podcastname, COALESCE(NULLIF(e.episodeartwork, ''), p.artworkurl) AS artwork,
                          e.episodeurl AS episodeurl, e.episodeduration AS episodeduration, e.episodepubdate AS episodepubdate,
                          (SELECT COUNT(*) FROM "DownloadedEpisodes" d WHERE d.episodeid = e.episodeid AND d.userid = p.userid) AS downloads
                   FROM "Episodes" e JOIN "Podcasts" p ON p.feedid = e.feedid
                   WHERE p.userid = $1 AND e.episodeid IN ({})"#,
                id_list(ids)
            ),
            [user_id],
            |r| AskEpisode {
                episode_id: r.int("episodeid")? as i32,
                podcast_id: r.int("podcastid")? as i32,
                title: r.str("episodetitle")?,
                podcast: r.str("podcastname")?,
                artwork: r.str("artwork")?,
                audio_url: r.str("episodeurl")?,
                duration: r.opt_int("episodeduration")?.unwrap_or(0),
                published: r.ts("episodepubdate")?.map(|d| d.format("%Y-%m-%dT%H:%M:%S").to_string()).unwrap_or_default(),
                downloaded: r.int("downloads")? > 0,
            }
        ))
    }

    /// The names of those of `ids` that are the user's podcasts.
    pub async fn ask_podcast_names(&self, user_id: i32, ids: &[i32]) -> AppResult<Vec<(i32, String)>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        Ok(fetch_all!(
            self,
            format!(
                r#"SELECT podcastid AS podcastid, podcastname AS podcastname FROM "Podcasts" WHERE userid = $1 AND podcastid IN ({})"#,
                id_list(ids)
            ),
            [user_id],
            |r| (r.int("podcastid")? as i32, r.str("podcastname")?)
        ))
    }

    /// The newest episodes of a podcast the user hasn't finished, started or hidden.
    pub async fn unplayed_episode_ids(&self, user_id: i32, podcast_id: i32, limit: i64) -> AppResult<Vec<i32>> {
        let mut ids = self.get_merged_podcast_ids(podcast_id).await?;
        ids.push(podcast_id);
        Ok(fetch_all!(
            self,
            format!(
                r#"SELECT e.episodeid AS episodeid
                   FROM "Episodes" e JOIN "Podcasts" p ON p.feedid = e.feedid
                   LEFT JOIN "UserEpisodeHistory" h ON h.episodeid = e.episodeid AND h.userid = p.userid
                   LEFT JOIN "UserEpisodeState" s ON s.episodeid = e.episodeid AND s.userid = p.userid
                   WHERE p.userid = $1 AND p.podcastid IN ({})
                     AND COALESCE(s.completed, FALSE) = FALSE AND COALESCE(s.hidden, FALSE) = FALSE
                     AND COALESCE(h.listenduration, 0) = 0
                   ORDER BY e.episodepubdate DESC, e.episodeid DESC LIMIT $2"#,
                id_list(&ids)
            ),
            [user_id, limit],
            |r| r.int("episodeid")? as i32
        ))
    }

    // Questions.

    /// Store a question as running; returns its id and its conversation's.
    pub async fn add_question(&self, new: &NewQuestion<'_>) -> AppResult<(i32, i32)> {
        let (podcast_id, episode_id) = match new.scope {
            AskScope::Library => (None, None),
            AskScope::Podcast(id) => (Some(id), None),
            AskScope::Episode(id) => (None, Some(id)),
        };
        let now = chrono::Utc::now().naive_utc();
        let ask_id: i32 = super::dialect_match!(self, {
            pg(pool) => {
                q::query_scalar(
                    r#"INSERT INTO "AskQuestions" (userid, threadid, podcastid, episodeid, question, status, createdat)
                       VALUES ($1, $2, $3, $4, $5, 'running', $6) RETURNING askid"#,
                )
                .bind(new.user_id)
                .bind(new.thread_id.unwrap_or(0))
                .bind(podcast_id)
                .bind(episode_id)
                .bind(new.question)
                .bind(now)
                .fetch_one(pool)
                .await?
            },
            mysql(pool) => {
                sqlx::query(
                    "INSERT INTO AskQuestions (UserID, ThreadID, PodcastID, EpisodeID, Question, Status, CreatedAt)
                     VALUES (?, ?, ?, ?, ?, 'running', ?)",
                )
                .bind(new.user_id)
                .bind(new.thread_id.unwrap_or(0))
                .bind(podcast_id)
                .bind(episode_id)
                .bind(new.question)
                .bind(now)
                .execute(pool)
                .await?
                .last_insert_id() as i32
            },
        });
        let thread_id = match new.thread_id {
            Some(id) => id,
            None => {
                execute!(self, r#"UPDATE "AskQuestions" SET threadid = $1 WHERE askid = $2"#, [ask_id, ask_id]);
                ask_id
            }
        };
        Ok((ask_id, thread_id))
    }

    /// Store how a question ended: `answer` when it's done, `error` when it failed.
    pub async fn finish_question(&self, ask_id: i32, answer: Option<&str>, error: Option<&str>) -> AppResult<()> {
        let status = if error.is_some() { "failed" } else { "done" };
        execute!(
            self,
            r#"UPDATE "AskQuestions" SET status = $1, errorcode = $2, answer = $3 WHERE askid = $4"#,
            [status, error, answer, ask_id]
        );
        Ok(())
    }

    /// Questions the previous process was working on ended with it.
    pub async fn fail_interrupted_questions(&self) -> AppResult<u64> {
        Ok(execute!(self, r#"UPDATE "AskQuestions" SET status = 'failed', errorcode = 'interrupted' WHERE status = $1"#, ["running"]))
    }

    pub async fn get_question(&self, user_id: i32, ask_id: i32) -> AppResult<Option<StoredQuestion>> {
        Ok(fetch_optional!(
            self,
            format!(r#"SELECT {QUESTION_COLUMNS} FROM "AskQuestions" WHERE userid = $1 AND askid = $2"#),
            [user_id, ask_id],
            |r| read_question!(r)
        ))
    }

    /// A conversation of the user's, oldest question first.
    pub async fn get_thread(&self, user_id: i32, thread_id: i32) -> AppResult<Vec<StoredQuestion>> {
        Ok(fetch_all!(
            self,
            format!(r#"SELECT {QUESTION_COLUMNS} FROM "AskQuestions" WHERE userid = $1 AND threadid = $2 ORDER BY askid"#),
            [user_id, thread_id],
            |r| read_question!(r)
        ))
    }

    /// The user's conversations, latest first.
    pub async fn list_threads(&self, user_id: i32, limit: i64, offset: i64) -> AppResult<Vec<StoredThread>> {
        Ok(fetch_all!(
            self,
            r#"SELECT q.threadid AS threadid, q.question AS question, q.podcastid AS podcastid, q.episodeid AS episodeid,
                      g.questions AS questions, q.createdat AS createdat
               FROM (SELECT threadid, MIN(askid) AS firstid, MAX(askid) AS lastid, COUNT(*) AS questions
                     FROM "AskQuestions" WHERE userid = $1 GROUP BY threadid) g
               JOIN "AskQuestions" q ON q.askid = g.firstid
               ORDER BY g.lastid DESC LIMIT $2 OFFSET $3"#,
            [user_id, limit, offset],
            |r| StoredThread {
                thread_id: r.int("threadid")? as i32,
                question: r.str("question")?,
                questions: r.int("questions")?,
                podcast_id: r.opt_int("podcastid")?.map(|v| v as i32),
                episode_id: r.opt_int("episodeid")?.map(|v| v as i32),
                created_at: r.ts("createdat")?.map(|t| t.and_utc().timestamp()).unwrap_or_default(),
            }
        ))
    }

    /// Delete one conversation of the user's, or all of them.
    pub async fn delete_threads(&self, user_id: i32, thread_id: Option<i32>) -> AppResult<u64> {
        Ok(match thread_id {
            Some(id) => execute!(self, r#"DELETE FROM "AskQuestions" WHERE userid = $1 AND threadid = $2"#, [user_id, id]),
            None => execute!(self, r#"DELETE FROM "AskQuestions" WHERE userid = $1"#, [user_id]),
        })
    }

    // Summaries. `owner` is None for one everybody with the episode shares.

    pub async fn get_summary(&self, episode_id: i32, owner: Option<i32>, version: &str) -> AppResult<Option<String>> {
        const COLUMNS: &str = r#"SELECT summary AS summary FROM "EpisodeSummaries" WHERE episodeid = $1 AND sourceversion = $2"#;
        Ok(match owner {
            Some(user) => fetch_optional!(
                self,
                format!("{COLUMNS} AND userid = $3 ORDER BY summaryid DESC"),
                [episode_id, version, user],
                |r| r.str("summary")?
            ),
            None => fetch_optional!(
                self,
                format!("{COLUMNS} AND userid IS NULL ORDER BY summaryid DESC"),
                [episode_id, version],
                |r| r.str("summary")?
            ),
        })
    }

    /// Store a summary in place of the one before it.
    pub async fn store_summary(&self, episode_id: i32, owner: Option<i32>, version: &str, summary: &str) -> AppResult<()> {
        self.delete_summary(episode_id, owner).await?;
        execute!(
            self,
            r#"INSERT INTO "EpisodeSummaries" (episodeid, userid, sourceversion, summary, createdat) VALUES ($1, $2, $3, $4, $5)"#,
            [episode_id, owner, version, summary, chrono::Utc::now().naive_utc()]
        );
        Ok(())
    }

    pub async fn delete_summary(&self, episode_id: i32, owner: Option<i32>) -> AppResult<()> {
        match owner {
            Some(user) => execute!(self, r#"DELETE FROM "EpisodeSummaries" WHERE episodeid = $1 AND userid = $2"#, [episode_id, user]),
            None => execute!(self, r#"DELETE FROM "EpisodeSummaries" WHERE episodeid = $1 AND userid IS NULL"#, [episode_id]),
        };
        Ok(())
    }

    // Recaps.

    /// When recaps are offered, and after how many days.
    pub async fn recap_settings(&self, user_id: i32) -> AppResult<(RecapMode, i32)> {
        let row = fetch_optional!(
            self,
            r#"SELECT recapmode AS recapmode, recapafterdays AS recapafterdays FROM "UserSettings" WHERE userid = $1"#,
            [user_id],
            |r| (r.str("recapmode")?, r.int("recapafterdays")? as i32)
        );
        let (mode, days) = row.unwrap_or(("ask".to_string(), 3));
        Ok((RecapMode::parse(&mode), days.max(1)))
    }

    pub async fn set_recap_settings(&self, user_id: i32, mode: RecapMode, after_days: i32) -> AppResult<()> {
        super::dialect_match!(self, {
            pg(pool) => {
                q::query(
                    r#"INSERT INTO "UserSettings" (userid, recapmode, recapafterdays, theme) VALUES ($1, $2, $3, 'Nordic')
                       ON CONFLICT (userid) DO UPDATE SET recapmode = EXCLUDED.recapmode, recapafterdays = EXCLUDED.recapafterdays"#,
                )
                .bind(user_id)
                .bind(mode.as_str())
                .bind(after_days)
                .execute(pool)
                .await?;
            },
            mysql(pool) => {
                sqlx::query(
                    "INSERT INTO UserSettings (UserID, RecapMode, RecapAfterDays, Theme) VALUES (?, ?, ?, 'Nordic')
                     ON DUPLICATE KEY UPDATE RecapMode = VALUES(RecapMode), RecapAfterDays = VALUES(RecapAfterDays)",
                )
                .bind(user_id)
                .bind(mode.as_str())
                .bind(after_days)
                .execute(pool)
                .await?;
            },
        });
        Ok(())
    }

    /// When the user last played an episode. None if they never did.
    pub async fn last_played(&self, user_id: i32, episode_id: i32) -> AppResult<Option<LastPlayed>> {
        // On the database's clock, which is what the date was written with.
        let row: Option<(Option<NaiveDateTime>, NaiveDateTime, Option<i32>, bool)> = super::dialect_match!(self, {
            pg(pool) => {
                q::query_as(
                    r#"SELECT h.listendate, NOW()::timestamp, e.episodeduration,
                              EXISTS (SELECT 1 FROM "UserEpisodeState" s WHERE s.episodeid = e.episodeid AND s.userid = h.userid AND s.completed)
                       FROM "UserEpisodeHistory" h JOIN "Episodes" e ON e.episodeid = h.episodeid
                       WHERE h.userid = $1 AND h.episodeid = $2"#,
                )
                .bind(user_id)
                .bind(episode_id)
                .fetch_optional(pool)
                .await?
            },
            mysql(pool) => {
                sqlx::query_as(
                    "SELECT CAST(h.ListenDate AS DATETIME), CAST(NOW() AS DATETIME), e.EpisodeDuration,
                            EXISTS (SELECT 1 FROM UserEpisodeState s WHERE s.EpisodeID = e.EpisodeID AND s.UserID = h.UserID AND s.Completed)
                     FROM UserEpisodeHistory h JOIN Episodes e ON e.EpisodeID = h.EpisodeID
                     WHERE h.UserID = ? AND h.EpisodeID = ?",
                )
                .bind(user_id)
                .bind(episode_id)
                .fetch_optional(pool)
                .await?
            },
        });
        Ok(row.and_then(|(at, now, duration, completed)| {
            Some(LastPlayed { seconds_ago: (now - at?).num_seconds(), duration: duration.unwrap_or(0), completed })
        }))
    }

    // Chapters. `owner` as for summaries.

    /// The stored chapters of an episode this user may see, as (source, transcript version, JSON):
    /// everybody's and their own.
    pub async fn stored_chapters(&self, user_id: i32, episode_id: i32) -> AppResult<Vec<(String, String, String)>> {
        Ok(fetch_all!(
            self,
            r#"SELECT source AS source, sourceversion AS sourceversion, chapters AS chapters FROM "EpisodeChapters"
               WHERE episodeid = $1 AND (userid IS NULL OR userid = $2) ORDER BY chaptersid DESC"#,
            [episode_id, user_id],
            |r| (r.str("source")?, r.str("sourceversion")?, r.str("chapters")?)
        ))
    }

    /// Store chapters in place of those from the same source before.
    pub async fn store_chapters(&self, episode_id: i32, owner: Option<i32>, source: &str, version: &str, chapters: &str) -> AppResult<()> {
        self.delete_chapters(episode_id, owner, source).await?;
        execute!(
            self,
            r#"INSERT INTO "EpisodeChapters" (episodeid, userid, source, sourceversion, chapters, createdat) VALUES ($1, $2, $3, $4, $5, $6)"#,
            [episode_id, owner, source, version, chapters, chrono::Utc::now().naive_utc()]
        );
        Ok(())
    }

    pub async fn delete_chapters(&self, episode_id: i32, owner: Option<i32>, source: &str) -> AppResult<()> {
        const DELETE: &str = r#"DELETE FROM "EpisodeChapters" WHERE episodeid = $1 AND source = $2"#;
        match owner {
            Some(user) => execute!(self, format!("{DELETE} AND userid = $3"), [episode_id, source, user]),
            None => execute!(self, format!("{DELETE} AND userid IS NULL"), [episode_id, source]),
        };
        Ok(())
    }

    /// Episodes transcribed here since `since` that have no chapters of their own, each with a user
    /// who has it.
    pub async fn episodes_to_divide(&self, since: chrono::NaiveDateTime) -> AppResult<Vec<(i32, i32)>> {
        Ok(fetch_all!(
            self,
            r#"SELECT e.episodeid AS episodeid, MIN(p.userid) AS userid FROM "EpisodeTranscripts" t
               JOIN "Episodes" e ON e.episodeid = t.episodeid
               JOIN "Podcasts" p ON p.feedid = e.feedid
               WHERE t.source = 'generated' AND t.status = 'complete' AND t.createdat > $1
                 AND (e.chaptersurl IS NULL OR e.chaptersurl = '') AND e.inlinechapters IS NULL
                 AND NOT EXISTS (SELECT 1 FROM "EpisodeChapters" c WHERE c.episodeid = e.episodeid AND c.source = 'embedded')
               GROUP BY e.episodeid ORDER BY e.episodeid DESC"#,
            [since],
            |r| (r.int("episodeid")? as i32, r.int("userid")? as i32)
        ))
    }
}
