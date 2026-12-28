//! The index for searching transcripts by meaning: for every transcript the vectors of its
//! passages, as one run of bytes (see `services::semantic::vectors`). No database extension is
//! involved: the bytes are read back and compared by the server. Who may see a transcript is
//! decided when searching, by `database::ask`.

use super::DatabasePool;
use crate::error::AppResult;
use crate::services::people::sql::{execute, fetch_all, fetch_optional};

/// The transcripts worth indexing: those somebody can ask about, and when an admin limited it to
/// chosen podcasts, somebody chose it for (for an uploaded one, who uploaded it). Not the feed's or
/// a user's where a generated one is used instead.
const INDEXABLE: &str = r#"FROM "EpisodeTranscripts" t
    JOIN "Episodes" e ON e.episodeid = t.episodeid
    WHERE t.status = 'complete' AND t.transcripttext IS NOT NULL
      AND EXISTS (SELECT 1 FROM "Podcasts" p WHERE p.feedid = e.feedid AND p.subscribed = TRUE
                  AND (t.userid IS NULL OR p.userid = t.userid)
                  AND (p.semanticsearch = TRUE
                       OR EXISTS (SELECT 1 FROM "AISettings" s WHERE s.aisettingsid = 1 AND s.semanticchosenonly = FALSE)))
      AND (t.source = 'generated' OR NOT EXISTS (
          SELECT 1 FROM "EpisodeTranscripts" g
          WHERE g.episodeid = t.episodeid AND g.source = 'generated' AND g.status = 'complete' AND g.transcripttext IS NOT NULL))"#;

/// How transcripts are searched by meaning (`AISettings`).
#[derive(Debug, Clone, Default)]
pub struct SemanticSettings {
    pub enabled: bool,
    /// Only podcasts somebody chose (`Podcasts.SemanticSearch`) are indexed.
    pub chosen_only: bool,
    pub model: EmbeddingModel,
}

/// Where vectors come from: the AI container, unless `remote`.
#[derive(Debug, Clone, Default)]
pub struct EmbeddingModel {
    pub remote: bool,
    pub url: Option<String>,
    pub model: Option<String>,
    /// Encrypted.
    pub api_key: Option<String>,
    /// How long its vectors should be, for models that can shorten them.
    pub asked_dimensions: Option<i32>,
    /// How long they are.
    pub dimensions: Option<i32>,
}

/// How far the index is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IndexSize {
    pub indexed: i64,
    pub transcripts: i64,
    pub passages: i64,
    pub bytes: i64,
}

pub struct IndexableTranscript {
    /// When it was stored: changes when the transcript is replaced.
    pub version: String,
    pub text: Option<String>,
    pub segments: Option<String>,
}

/// The vectors of a transcript, ready to be stored.
pub struct TranscriptVectors<'a> {
    pub transcript_id: i32,
    pub version: &'a str,
    pub model: &'a str,
    pub dimensions: i32,
    pub passages: i32,
    /// See `vectors::centre`.
    pub centre: Vec<u8>,
    pub vectors: Vec<u8>,
}

impl DatabasePool {
    /// What a cast to text and to a 64-bit integer is called.
    fn cast_types(&self) -> (&'static str, &'static str) {
        match self {
            DatabasePool::MySQL(_) => ("CHAR", "SIGNED"),
            _ => ("TEXT", "BIGINT"),
        }
    }

    pub async fn semantic_settings(&self) -> AppResult<SemanticSettings> {
        let found = fetch_optional!(
            self,
            r#"SELECT semanticsearch AS semanticsearch, semanticchosenonly AS semanticchosenonly,
                      embeddingbackend AS embeddingbackend, embeddingurl AS embeddingurl, embeddingmodel AS embeddingmodel,
                      embeddingapikey AS embeddingapikey, embeddingaskeddimensions AS embeddingaskeddimensions,
                      embeddingdimensions AS embeddingdimensions
               FROM "AISettings" WHERE aisettingsid = 1"#,
            [],
            |r| SemanticSettings {
                enabled: r.flag("semanticsearch")?,
                chosen_only: r.flag("semanticchosenonly")?,
                model: EmbeddingModel {
                    remote: r.opt_str("embeddingbackend")?.as_deref() == Some("remote"),
                    url: r.opt_str("embeddingurl")?,
                    model: r.opt_str("embeddingmodel")?,
                    api_key: r.opt_str("embeddingapikey")?,
                    asked_dimensions: r.opt_int("embeddingaskeddimensions")?.map(|n| n as i32),
                    dimensions: r.opt_int("embeddingdimensions")?.map(|n| n as i32),
                },
            }
        );
        Ok(found.unwrap_or_default())
    }

    pub async fn set_embedding_model(&self, m: &EmbeddingModel) -> AppResult<()> {
        execute!(
            self,
            r#"UPDATE "AISettings" SET embeddingbackend = $1, embeddingurl = $2, embeddingmodel = $3, embeddingapikey = $4,
                      embeddingaskeddimensions = $5, embeddingdimensions = $6, updatedat = CURRENT_TIMESTAMP WHERE aisettingsid = 1"#,
            [if m.remote { "remote" } else { "container" }, m.url.clone(), m.model.clone(), m.api_key.clone(), m.asked_dimensions, m.dimensions]
        );
        Ok(())
    }

    pub async fn set_semantic_chosen_only(&self, on: bool) -> AppResult<()> {
        execute!(self, r#"UPDATE "AISettings" SET semanticchosenonly = $1, updatedat = CURRENT_TIMESTAMP WHERE aisettingsid = 1"#, [on]);
        Ok(())
    }

    /// Podcasts somebody follows and chose to have indexed.
    pub async fn podcasts_chosen_for_meaning(&self) -> AppResult<i64> {
        let found = fetch_all!(
            self,
            r#"SELECT COUNT(DISTINCT feedid) AS n FROM "Podcasts" WHERE semanticsearch = TRUE AND subscribed = TRUE"#,
            [],
            |r| r.int("n")?
        );
        Ok(found.first().copied().unwrap_or_default())
    }

    pub async fn podcast_chosen_for_meaning(&self, podcast_id: i32) -> AppResult<bool> {
        let found = fetch_optional!(self, r#"SELECT semanticsearch AS chosen FROM "Podcasts" WHERE podcastid = $1"#, [podcast_id], |r| r
            .flag("chosen")?);
        Ok(found.unwrap_or(false))
    }

    pub async fn choose_podcast_for_meaning(&self, podcast_id: i32, user_id: i32, on: bool) -> AppResult<()> {
        execute!(self, r#"UPDATE "Podcasts" SET semanticsearch = $1 WHERE podcastid = $2 AND userid = $3"#, [on, podcast_id, user_id]);
        Ok(())
    }

    /// Whether anything in the index was made by a model whose key doesn't start with `prefix`.
    pub async fn semantic_index_of_other_model(&self, prefix: &str) -> AppResult<bool> {
        let models = fetch_all!(self, r#"SELECT DISTINCT model AS model FROM "TranscriptVectors""#, [], |r| r.str("model")?);
        Ok(models.iter().any(|m| !m.starts_with(prefix)))
    }

    pub async fn set_semantic_search_enabled(&self, on: bool) -> AppResult<()> {
        execute!(self, r#"UPDATE "AISettings" SET semanticsearch = $1, updatedat = CURRENT_TIMESTAMP WHERE aisettingsid = 1"#, [on]);
        Ok(())
    }

    /// Everything in the index, of whichever model; `transcripts` counts what it should hold.
    pub async fn semantic_index_size(&self) -> AppResult<IndexSize> {
        let (_, int) = self.cast_types();
        let stored = fetch_all!(
            self,
            format!(
                r#"SELECT COUNT(*) AS indexed, CAST(COALESCE(SUM(passages), 0) AS {int}) AS passages,
                          CAST(COALESCE(SUM(passages * dimensions), 0) AS {int}) AS bytes FROM "TranscriptVectors""#
            ),
            [],
            |r| (r.int("indexed")?, r.int("passages")?, r.int("bytes")?)
        );
        let transcripts = fetch_all!(self, format!("SELECT COUNT(*) AS n {INDEXABLE}"), [], |r| r.int("n")?);
        let (indexed, passages, bytes) = stored.first().copied().unwrap_or_default();
        Ok(IndexSize { indexed, transcripts: transcripts.first().copied().unwrap_or_default(), passages, bytes })
    }

    /// Transcripts `model` hasn't gone through yet, newest episodes first.
    pub async fn transcripts_to_index(&self, model: &str) -> AppResult<Vec<i32>> {
        Ok(fetch_all!(
            self,
            format!(
                r#"SELECT t.transcriptid AS transcriptid {INDEXABLE}
                   AND NOT EXISTS (SELECT 1 FROM "TranscriptVectors" v WHERE v.transcriptid = t.transcriptid AND v.model = $1)
                   ORDER BY e.episodepubdate DESC, t.transcriptid DESC"#
            ),
            [model],
            |r| r.int("transcriptid")? as i32
        ))
    }

    /// None when it's gone.
    pub async fn transcript_to_index(&self, transcript_id: i32) -> AppResult<Option<IndexableTranscript>> {
        let (text, _) = self.cast_types();
        Ok(fetch_optional!(
            self,
            format!(
                r#"SELECT CAST(createdat AS {text}) AS version, transcripttext AS transcripttext, CAST(segments AS {text}) AS segments
                   FROM "EpisodeTranscripts" WHERE transcriptid = $1 AND status = 'complete'"#
            ),
            [transcript_id],
            |r| IndexableTranscript { version: r.str("version")?, text: r.opt_str("transcripttext")?, segments: r.opt_str("segments")? }
        ))
    }

    /// Store the vectors, unless the transcript was replaced or removed since it was read, or search
    /// by meaning turned off.
    pub async fn store_transcript_vectors(&self, v: TranscriptVectors<'_>) -> AppResult<bool> {
        let (text, _) = self.cast_types();
        execute!(self, r#"DELETE FROM "TranscriptVectors" WHERE transcriptid = $1 AND model <> $2"#, [v.transcript_id, v.model]);
        // The database can't tell what kind of value a bare placeholder in a SELECT is.
        let (int, bytes, name) = match self {
            DatabasePool::Postgres(_) => ("::int", "::bytea", "::varchar"),
            _ => ("", "", ""),
        };
        // Another process of the server may be at it too.
        let (insert, conflict) = match self {
            DatabasePool::MySQL(_) => ("INSERT IGNORE INTO", ""),
            _ => ("INSERT INTO", " ON CONFLICT (transcriptid) DO NOTHING"),
        };
        Ok(execute!(
            self,
            format!(
                r#"{insert} "TranscriptVectors" (transcriptid, model, dimensions, passages, centre, vectors)
                   SELECT t.transcriptid, $1{name}, $2{int}, $3{int}, $4{bytes}, $5{bytes} FROM "EpisodeTranscripts" t
                   WHERE t.transcriptid = $6 AND CAST(t.createdat AS {text}) = $7
                     AND EXISTS (SELECT 1 FROM "AISettings" s WHERE s.aisettingsid = 1 AND s.semanticsearch = TRUE){conflict}"#
            ),
            [v.model, v.dimensions, v.passages, v.centre, v.vectors, v.transcript_id, v.version]
        ) > 0)
    }

    /// Forget the vectors of the transcript this user uploaded, which is about to be replaced.
    pub async fn delete_uploaded_vectors(&self, episode_id: i32, user_id: i32) -> AppResult<()> {
        execute!(
            self,
            r#"DELETE FROM "TranscriptVectors" WHERE transcriptid IN
               (SELECT t.transcriptid FROM "EpisodeTranscripts" t WHERE t.episodeid = $1 AND t.userid = $2)"#,
            [episode_id, user_id]
        );
        Ok(())
    }

    /// Remove what isn't searched: made with another model, or of transcripts nobody can ask about
    /// anymore. Those of deleted transcripts go with them.
    pub async fn prune_semantic_index(&self, model: &str) -> AppResult<u64> {
        let other = execute!(self, r#"DELETE FROM "TranscriptVectors" WHERE model <> $1"#, [model]);
        let unused =
            execute!(self, format!(r#"DELETE FROM "TranscriptVectors" WHERE transcriptid NOT IN (SELECT t.transcriptid {INDEXABLE})"#), []);
        Ok(other + unused)
    }

    pub async fn delete_semantic_index(&self) -> AppResult<()> {
        execute!(self, r#"DELETE FROM "TranscriptVectors""#, []);
        Ok(())
    }

    /// The model a transcript was indexed with.
    pub async fn transcript_model(&self, transcript_id: i32) -> AppResult<Option<String>> {
        Ok(fetch_optional!(self, r#"SELECT model AS model FROM "TranscriptVectors" WHERE transcriptid = $1"#, [transcript_id], |r| r
            .str("model")?))
    }

    /// The centres of these transcripts: a small part of the index, whose size is a vector for each.
    pub async fn transcript_centres(&self, model: &str, transcript_ids: &[i32]) -> AppResult<Vec<(i32, Vec<u8>)>> {
        let mut out = Vec::with_capacity(transcript_ids.len());
        for some in transcript_ids.chunks(1000) {
            let ids = some.iter().map(i32::to_string).collect::<Vec<_>>().join(", ");
            out.extend(fetch_all!(
                self,
                format!(
                    r#"SELECT transcriptid AS transcriptid, centre AS centre FROM "TranscriptVectors"
                       WHERE model = $1 AND centre IS NOT NULL AND passages > 0 AND transcriptid IN ({ids})"#
                ),
                [model],
                |r| (r.int("transcriptid")? as i32, r.bytes("centre")?)
            ));
        }
        Ok(out)
    }

    /// Indexed transcripts whose centre isn't known: which, how long their vectors are, and those.
    pub async fn vectors_without_centre(&self, model: &str, limit: i64) -> AppResult<Vec<(i32, i64, Vec<u8>)>> {
        Ok(fetch_all!(
            self,
            r#"SELECT transcriptid AS transcriptid, dimensions AS dimensions, vectors AS vectors FROM "TranscriptVectors"
               WHERE model = $1 AND centre IS NULL ORDER BY transcriptid LIMIT $2"#,
            [model, limit],
            |r| (r.int("transcriptid")? as i32, r.int("dimensions")?, r.bytes("vectors")?)
        ))
    }

    pub async fn store_centre(&self, transcript_id: i32, model: &str, centre: Vec<u8>) -> AppResult<()> {
        execute!(self, r#"UPDATE "TranscriptVectors" SET centre = $1 WHERE transcriptid = $2 AND model = $3"#, [centre, transcript_id, model]);
        Ok(())
    }

    /// Episodes the user hid.
    pub async fn hidden_episodes(&self, user_id: i32) -> AppResult<std::collections::HashSet<i32>> {
        let ids = fetch_all!(
            self,
            r#"SELECT episodeid AS episodeid FROM "UserEpisodeState" WHERE userid = $1 AND hidden = TRUE"#,
            [user_id],
            |r| r.int("episodeid")? as i32
        );
        Ok(ids.into_iter().collect())
    }

    /// The vectors `model` made of these transcripts. The caller checked who may see them.
    pub async fn transcript_vectors(&self, model: &str, transcript_ids: &[i32]) -> AppResult<Vec<(i32, Vec<u8>)>> {
        if transcript_ids.is_empty() {
            return Ok(Vec::new());
        }
        let ids = transcript_ids.iter().map(i32::to_string).collect::<Vec<_>>().join(", ");
        Ok(fetch_all!(
            self,
            format!(r#"SELECT transcriptid AS transcriptid, vectors AS vectors FROM "TranscriptVectors" WHERE model = $1 AND transcriptid IN ({ids})"#),
            [model],
            |r| (r.int("transcriptid")? as i32, r.bytes("vectors")?)
        ))
    }
}
