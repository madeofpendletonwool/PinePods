//! Searching transcripts by meaning. Each passage of a transcript is turned into a vector by a small
//! embedding model, in the `pinepods-ai` container or on a server the admin named; passages whose
//! vectors point the same way as the question's are about the same thing, whatever the words or the
//! language.
//!
//! Off until an admin turns it on. Words are always searched too, and everything here may fail or
//! be missing without a question noticing: then only words are used. Passages and questions are
//! never logged.

mod index;
pub mod related;
pub mod remote;
pub mod vectors;

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use tracing::debug;

use crate::database::semantic::EmbeddingModel;
use crate::error::{AppError, AppResult};
use crate::services::ai_client::{self, EmbedKind};
use crate::AppState;
use remote::Remote;
use vectors::{Best, Hit};

pub use index::run as update_index;

/// Changes with anything about what a passage is, so an index made the old way is made again.
const PASSAGE_FORMAT: &str = "p1";
/// For the question. The model may have to be loaded first; after this words have to do.
const QUESTION_TIMEOUT: Duration = Duration::from_secs(12);
/// Transcripts compared at a time, which bounds the memory a search takes: at 384 dimensions about
/// 38 KB for an hour, so a few megabytes. Fewer when vectors are longer.
const COMPARED_AT_ONCE: usize = 100;
/// A remote server that didn't answer isn't asked about questions for this long, so they don't all
/// wait for it.
const LEAVE_ALONE: Duration = Duration::from_secs(60);

/// What the index job is up to, for the settings page.
#[derive(Default)]
pub struct SemanticState {
    /// Why the last run stopped early.
    problem: Mutex<Option<Problem>>,
    /// Transcripts that couldn't be embedded, and when; left alone for a while.
    skipped: Mutex<HashMap<i32, Instant>>,
    /// When the remote server last didn't answer a question.
    down: Mutex<Option<Instant>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Problem {
    /// The embedding model can't be reached.
    Unreachable,
    /// It answers with errors.
    Failed,
    /// The remote server refuses: the key, the model's name or the balance.
    Refused,
}

const CONTAINER_KEYS: &str = "container:";

/// The same model may move to another server, but one with vectors of another length isn't the same.
fn remote_key(model: &str, dimensions: i32) -> String {
    format!("remote:{model}:{dimensions}:{PASSAGE_FORMAT}")
}

/// Turns text into vectors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Embedder {
    /// Stored with every vector: only vectors of the same model and kind of passage compare.
    pub key: String,
    /// None: the AI container.
    remote: Option<Remote>,
}

impl Embedder {
    /// The one that can be used now, if any.
    pub async fn current(state: &AppState, model: &EmbeddingModel) -> Option<Embedder> {
        if !state.ai_available.is_enabled() {
            return None;
        }
        if model.remote {
            let remote = Remote::from_settings(&state.db_pool, model).await?;
            return Some(Embedder { key: remote_key(&remote.model, remote.dimensions?), remote: Some(remote) });
        }
        if !state.ai_available.is_available() {
            return None;
        }
        let model = state.ai_available.embed_model()?;
        Some(Embedder { key: format!("{CONTAINER_KEYS}{model}:{PASSAGE_FORMAT}"), remote: None })
    }

    /// The current one, while search by meaning is on.
    pub async fn in_use(state: &AppState) -> AppResult<Option<Embedder>> {
        let settings = state.db_pool.semantic_settings().await?;
        Ok(if settings.enabled { Embedder::current(state, &settings.model).await } else { None })
    }

    /// One vector for each text.
    async fn embed(&self, kind: EmbedKind, texts: &[String], timeout: Duration) -> Result<Vec<Vec<i8>>, ai_client::EmbedError> {
        let found = match &self.remote {
            Some(remote) => remote.embed(kind, texts, timeout).await?,
            None => ai_client::embed(kind, texts, timeout).await?,
        };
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
    if transcripts.is_empty() {
        return Ok(Vec::new());
    }
    let Some(embedder) = Embedder::in_use(state).await? else { return Ok(Vec::new()) };
    if index::lock(&state.semantic.down).is_some_and(|since| since.elapsed() < LEAVE_ALONE) {
        return Ok(Vec::new());
    }
    let query = match embedder.embed(EmbedKind::Query, &[question.to_string()], QUESTION_TIMEOUT).await {
        Ok(mut vectors) => vectors.swap_remove(0),
        Err(e) => {
            if embedder.remote.is_some() && matches!(e, ai_client::EmbedError::Unreachable(_)) {
                *index::lock(&state.semantic.down) = Some(Instant::now());
            }
            return Err(AppError::internal(e.to_string()));
        }
    };
    let at_once = (COMPARED_AT_ONCE * 384 / query.len()).clamp(5, COMPARED_AT_ONCE);
    let mut best = Best::new(query, keep, each);
    for ids in transcripts.chunks(at_once) {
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
    /// There's an embedding model to do it with: the AI container is connected and can, or a
    /// remote one is set up.
    pub supported: bool,
    /// Only podcasts somebody chose are indexed.
    pub chosen_only: bool,
    /// How many podcasts are chosen.
    pub chosen_podcasts: i64,
    pub model: ModelStatus,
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

/// Where the vectors come from.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct ModelStatus {
    /// All indexed transcripts and all questions are sent to `url`. Otherwise they stay in the AI
    /// container.
    pub remote: bool,
    pub url: Option<String>,
    pub model: Option<String>,
    pub has_api_key: bool,
    /// The length its vectors are asked to have.
    pub asked_dimensions: Option<i32>,
    /// The length they have.
    pub dimensions: Option<i32>,
}

pub async fn status(state: &AppState) -> AppResult<SemanticStatus> {
    let settings = state.db_pool.semantic_settings().await?;
    let enabled = settings.enabled;
    let supported = Embedder::current(state, &settings.model).await.is_some();
    let m = settings.model;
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
        chosen_only: settings.chosen_only,
        chosen_podcasts: state.db_pool.podcasts_chosen_for_meaning().await?,
        model: ModelStatus {
            remote: m.remote,
            url: m.url,
            model: m.model,
            has_api_key: m.api_key.is_some(),
            asked_dimensions: m.asked_dimensions,
            dimensions: m.dimensions,
        },
        state: index_state,
        problem: problem.filter(|_| index_state == IndexState::Indexing),
        indexed: size.indexed,
        transcripts: size.transcripts,
        passages: size.passages,
        bytes: size.bytes,
    })
}

/// Start over with transcripts and servers that didn't work.
fn forget_problems(state: &AppState) {
    index::lock(&state.semantic.skipped).clear();
    *index::lock(&state.semantic.problem) = None;
    *index::lock(&state.semantic.down) = None;
}

/// Turn search by meaning on or off, and delete the index if asked to. `chosen_only` limits it to
/// podcasts that were chosen; what's indexed of others is removed.
pub async fn set_enabled(state: &AppState, on: bool, chosen_only: Option<bool>, delete_index: bool) -> AppResult<()> {
    if let Some(chosen_only) = chosen_only {
        state.db_pool.set_semantic_chosen_only(chosen_only).await?;
    }
    state.db_pool.set_semantic_search_enabled(on).await?;
    forget_problems(state);
    if !on && delete_index {
        state.db_pool.delete_semantic_index().await?;
    }
    if on {
        index::start(state);
    }
    Ok(())
}

/// A change of where the vectors come from.
#[derive(Default, serde::Deserialize, utoipa::ToSchema)]
pub struct ModelChange {
    /// Use an OpenAI-compatible server rather than the AI container.
    pub remote: bool,
    /// Its address with the API version, like `https://api.openai.com/v1`.
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    /// Absent keeps the one that's stored.
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub clear_api_key: bool,
    /// Ask for vectors of this length, for models that can shorten them. Shorter ones take less space.
    #[serde(default)]
    pub dimensions: Option<i32>,
    /// Another model needs an index of its own. Without this, the change is refused with 409 when
    /// that would replace an existing one.
    #[serde(default)]
    pub rebuild: bool,
}

/// Change the embedding model. A remote one is tried first, with a text of ours.
pub async fn set_model(state: &AppState, change: ModelChange) -> AppResult<()> {
    let db = &state.db_pool;
    let stored = db.semantic_settings().await?.model;
    let mut next = EmbeddingModel { remote: change.remote, ..stored };
    let mut keys = CONTAINER_KEYS.to_string();
    if change.remote {
        let filled = |v: Option<String>| v.map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        next.url = Some(remote::base_url(&filled(change.url).ok_or_else(|| AppError::bad_request("The server's address is missing."))?));
        let model = filled(change.model).ok_or_else(|| AppError::bad_request("The name of the model is missing."))?;
        if model.chars().count() > 200 {
            return Err(AppError::bad_request("The name of the model is too long."));
        }
        next.model = Some(model.clone());
        next.asked_dimensions = change.dimensions.filter(|n| *n > 0);
        if change.clear_api_key {
            next.api_key = None;
        } else if let Some(key) = filled(change.api_key) {
            next.api_key = Some(db.encrypt_password(&key).await?);
        }
        next.dimensions = None;
        let remote = Remote::from_settings(db, &next)
            .await
            .ok_or_else(|| AppError::bad_request("The stored API key can't be read. Enter it again."))?;
        let dimensions = remote.try_out().await.map_err(AppError::bad_request)?;
        next.dimensions = Some(dimensions);
        keys = remote_key(&model, dimensions);
    }
    if !change.rebuild && db.semantic_index_of_other_model(&keys).await? {
        return Err(AppError::conflict("Another model needs a new index. Confirm that the current one is replaced."));
    }
    db.set_embedding_model(&next).await?;
    forget_problems(state);
    index::start(state);
    Ok(())
}
