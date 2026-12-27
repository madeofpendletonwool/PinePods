//! Making the index, transcript by transcript. The table itself says what's left to do, so it goes
//! on after a restart where it was, and a replaced transcript is simply missing from it.

use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tracing::{info, warn};

use super::vectors;
use super::{Embedder, Problem};
use crate::database::semantic::TranscriptVectors;
use crate::error::{AppError, AppResult};
use crate::services::ai_client::{EmbedError, EmbedKind};
use crate::services::ask::passages;
use crate::services::scheduler::{self, JobKind};
use crate::AppState;

/// Texts per request: a few seconds of work, so the container can turn to others in between.
const TEXTS_AT_ONCE: usize = 32;
/// The first request downloads the model.
const PASSAGES_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// After each transcript, a rest of this share of the time it took: indexing a library takes hours,
/// and the server has other things to do.
const REST: f64 = 0.5;
/// This many transcripts failing in a row is a problem with the model, not with them.
const GIVE_UP_AFTER: usize = 3;
/// How long a transcript that failed is left alone.
const SKIP_FOR: Duration = Duration::from_secs(6 * 3600);

pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Start now rather than at the next minute.
pub(super) fn start(state: &AppState) {
    let state = state.clone();
    tokio::spawn(async move { scheduler::guarded(JobKind::SemanticIndex, run(&state)).await });
}

/// Index what isn't yet, until all is, search by meaning is turned off or the model is gone.
pub async fn run(state: &AppState) -> AppResult<()> {
    let Some(embedder) = Embedder::in_use(state).await? else { return Ok(()) };
    state.db_pool.prune_semantic_index(&embedder.key).await?;
    super::related::fill_in_centres(state, &embedder).await?;
    let mut todo = state.db_pool.transcripts_to_index(&embedder.key).await?;
    {
        let mut skipped = lock(&state.semantic.skipped);
        skipped.retain(|_, since| since.elapsed() < SKIP_FOR);
        todo.retain(|id| !skipped.contains_key(id));
    }
    if todo.is_empty() {
        *lock(&state.semantic.problem) = None;
        return Ok(());
    }
    let (began, mut done, mut failed) = (Instant::now(), 0, Vec::new());
    let skip = |failed: &mut Vec<i32>| lock(&state.semantic.skipped).extend(failed.drain(..).map(|id| (id, Instant::now())));
    for transcript_id in todo {
        if Embedder::in_use(state).await?.as_ref() != Some(&embedder) {
            break;
        }
        let started = Instant::now();
        match index(state, &embedder, transcript_id).await? {
            Ok(()) => {
                done += 1;
                skip(&mut failed);
                *lock(&state.semantic.problem) = None;
            }
            Err(EmbedError::Unreachable(e)) => {
                warn!("Indexing transcripts stopped, the embedding model can't be reached: {}", e);
                *lock(&state.semantic.problem) = Some(Problem::Unreachable);
                break;
            }
            Err(EmbedError::Refused(status)) => {
                warn!("Indexing transcripts stopped, the embedding server refuses with status {}", status);
                *lock(&state.semantic.problem) = Some(Problem::Refused);
                break;
            }
            Err(EmbedError::Failed(e)) => {
                warn!("Transcript {} couldn't be indexed: {}", transcript_id, e);
                failed.push(transcript_id);
                if failed.len() >= GIVE_UP_AFTER {
                    // Not their fault: all of them are tried again.
                    failed.clear();
                    *lock(&state.semantic.problem) = Some(Problem::Failed);
                    break;
                }
            }
        }
        tokio::time::sleep(started.elapsed().mul_f64(REST)).await;
    }
    skip(&mut failed);
    if done > 0 {
        info!("Indexed {} transcripts for search by meaning in {:.0}s", done, began.elapsed().as_secs_f64());
    }
    Ok(())
}

async fn index(state: &AppState, embedder: &Embedder, transcript_id: i32) -> AppResult<Result<(), EmbedError>> {
    let Some(t) = state.db_pool.transcript_to_index(transcript_id).await? else { return Ok(Ok(())) };
    let texts = tokio::task::spawn_blocking(move || passages::texts(&passages::lines(t.segments.as_deref(), t.text.as_deref())))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?;
    let mut found: Vec<Vec<i8>> = Vec::with_capacity(texts.len());
    for some in texts.chunks(TEXTS_AT_ONCE) {
        match embedder.embed(EmbedKind::Passage, some, PASSAGES_TIMEOUT).await {
            Ok(vectors) => found.extend(vectors),
            Err(e) => return Ok(Err(e)),
        }
    }
    // One without any text counts as done too.
    let dimensions = found.first().map_or(0, Vec::len);
    if found.iter().any(|v| v.len() != dimensions) {
        return Ok(Err(EmbedError::Failed("vectors of different lengths".to_string())));
    }
    let stored = vectors::to_bytes(&found);
    state
        .db_pool
        .store_transcript_vectors(TranscriptVectors {
            transcript_id,
            version: &t.version,
            model: &embedder.key,
            dimensions: dimensions as i32,
            passages: found.len() as i32,
            centre: vectors::centre(&stored, dimensions),
            vectors: stored,
        })
        .await?;
    Ok(Ok(()))
}
