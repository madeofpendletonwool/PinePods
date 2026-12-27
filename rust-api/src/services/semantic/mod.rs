//! Searching transcripts by meaning. Each passage of a transcript is turned into a vector by a small
//! embedding model in the `pinepods-ai` container; passages whose vectors point the same way as the
//! question's are about the same thing, whatever the words or the language.
//!
//! Off until an admin turns it on. Words are always searched too, and everything here may fail or
//! be missing without a question noticing: then only words are used. Passages and questions are
//! never logged.

mod index;
pub mod vectors;

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use tracing::debug;

use crate::error::{AppError, AppResult};
use crate::services::ai_client::{self, EmbedKind};
use crate::AppState;
use vectors::{Best, Hit};

pub use index::run as update_index;

/// Changes with anything about what a passage is, so an index made the old way is made again.
const PASSAGE_FORMAT: &str = "p1";
/// For the question. The model may have to be loaded first; after this words have to do.
const QUESTION_TIMEOUT: Duration = Duration::from_secs(12);
/// Transcripts compared at a time, which bounds the memory a search takes: at about 38 KB for an
/// hour, a few megabytes.
const COMPARED_AT_ONCE: usize = 100;

/// What the index job is up to, for the settings page.
#[derive(Default)]
pub struct SemanticState {
    /// Why the last run stopped early.
    problem: Mutex<Option<Problem>>,
    /// Transcripts that couldn't be embedded, and when; left alone for a while.
    skipped: Mutex<HashMap<i32, Instant>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Problem {
    /// The embedding model can't be reached.
    Unreachable,
    /// It answers with errors.
    Failed,
}

/// Turns text into vectors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Embedder {
    /// Stored with every vector: only vectors of the same model and kind of passage compare.
    pub key: String,
}

impl Embedder {
    /// The one that can be used now, if any.
    pub fn current(state: &AppState) -> Option<Embedder> {
        if !state.ai_available.is_available() {
            return None;
        }
        let model = state.ai_available.embed_model()?;
        Some(Embedder { key: format!("container:{model}:{PASSAGE_FORMAT}") })
    }

    /// One vector for each text.
    async fn embed(&self, kind: EmbedKind, texts: &[String], timeout: Duration) -> Result<Vec<Vec<i8>>, ai_client::EmbedError> {
        let found = ai_client::embed(kind, texts, timeout).await?;
        let dimensions = found.first().map_or(0, Vec::len);
        if found.len() != texts.len() || dimensions == 0 || found.iter().any(|v| v.len() != dimensions) {
            return Err(ai_client::EmbedError::Failed("unexpected vectors".to_string()));
        }
        found
            .iter()
            .map(|v| vectors::pack(v))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| ai_client::EmbedError::Failed("a vector without a direction".to_string()))
    }
}

/// The passages of `transcripts` closest in meaning to `question`, best first. Empty when search by
/// meaning is off or can't be used right now. `transcripts` are those the user may read.
pub async fn alike(state: &AppState, transcripts: &[i32], question: &str, keep: usize, each: usize) -> Vec<Hit> {
    match find(state, transcripts, question, keep, each).await {
        Ok(hits) => hits,
        Err(e) => {
            debug!("Searching by meaning failed, using words only: {}", e);
            Vec::new()
        }
    }
}

async fn find(state: &AppState, transcripts: &[i32], question: &str, keep: usize, each: usize) -> AppResult<Vec<Hit>> {
    if transcripts.is_empty() || !state.db_pool.semantic_search_enabled().await? {
        return Ok(Vec::new());
    }
    let Some(embedder) = Embedder::current(state) else { return Ok(Vec::new()) };
    let query = embedder
        .embed(EmbedKind::Query, &[question.to_string()], QUESTION_TIMEOUT)
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
        .swap_remove(0);
    let mut best = Best::new(query, keep, each);
    for ids in transcripts.chunks(COMPARED_AT_ONCE) {
        let stored = state.db_pool.transcript_vectors(&embedder.key, ids).await?;
        best = tokio::task::spawn_blocking(move || {
            for (id, vectors) in &stored {
                best.look_through(*id, vectors);
            }
            best
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))?;
    }
    Ok(best.hits())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum IndexState {
    /// Off; there may still be an index.
    Off,
    /// Working through transcripts, or about to.
    Indexing,
    /// Everything is indexed.
    Ready,
    /// The embedding model isn't there right now. Words are searched meanwhile.
    Waiting,
}

/// Search by meaning, as the settings show it.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct SemanticStatus {
    pub enabled: bool,
    /// The AI container is connected and can do it.
    pub supported: bool,
    pub state: IndexState,
    pub problem: Option<Problem>,
    /// Transcripts in the index.
    pub indexed: i64,
    /// Transcripts there are to index.
    pub transcripts: i64,
    pub passages: i64,
    /// Size of the index in the database.
    pub bytes: i64,
}

pub async fn status(state: &AppState) -> AppResult<SemanticStatus> {
    let enabled = state.db_pool.semantic_search_enabled().await?;
    let supported = Embedder::current(state).is_some();
    let size = state.db_pool.semantic_index_size().await?;
    let problem = *index::lock(&state.semantic.problem);
    let skipped = index::lock(&state.semantic.skipped).len() as i64;
    let index_state = match (enabled, supported) {
        (false, _) => IndexState::Off,
        (true, false) => IndexState::Waiting,
        (true, true) if size.indexed + skipped >= size.transcripts => IndexState::Ready,
        (true, true) => IndexState::Indexing,
    };
    Ok(SemanticStatus {
        enabled,
        supported,
        state: index_state,
        problem: problem.filter(|_| index_state == IndexState::Indexing),
        indexed: size.indexed,
        transcripts: size.transcripts,
        passages: size.passages,
        bytes: size.bytes,
    })
}

/// Turn search by meaning on or off, and delete the index if asked to.
pub async fn set_enabled(state: &AppState, on: bool, delete_index: bool) -> AppResult<()> {
    state.db_pool.set_semantic_search_enabled(on).await?;
    index::lock(&state.semantic.skipped).clear();
    *index::lock(&state.semantic.problem) = None;
    if !on && delete_index {
        state.db_pool.delete_semantic_index().await?;
    }
    if on {
        index::start(state);
    }
    Ok(())
}
