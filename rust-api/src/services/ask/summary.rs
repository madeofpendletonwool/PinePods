//! Summaries of episodes: made from the transcript when somebody asks, then kept. One made from a
//! feed or generated transcript is everybody's who has the episode. One made from a transcript a
//! user uploaded is theirs alone, as the transcript is. Only the transcript goes into a summary.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use super::passages::{quoted, Line};
use super::prompts::{self, MAX_POINTS};
use super::{available, chat, lock, Failure, ModelFailure, Stage};
use crate::database::ask::{AskEpisode, AskScope, ReadableTranscript};
use crate::error::{AppError, AppResult};
use crate::services::language_model::estimate_tokens;
use crate::services::uploaded_transcripts::SOURCE_UPLOAD;
use crate::AppState;

/// Parts of a long transcript the model reads one by one; longer ones are sampled evenly.
const MAX_PARTS: usize = 20;
/// Episodes one "catch me up" covers.
pub const CATCH_UP_EPISODES: i64 = 5;
const SUMMARY_TIMEOUT: Duration = Duration::from_secs(90 * 60);
/// How long a failure is reported before the summary can simply be asked for again.
const KEEP_FAILED: Duration = Duration::from_secs(600);

/// Episode, and the user it's private to.
pub type JobKey = (i32, Option<i32>);

pub struct Job {
    version: String,
    progress: f64,
    stage: Stage,
    failed: Option<(Failure, Instant)>,
}

impl Job {
    pub fn running(&self) -> bool {
        self.failed.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct SummaryPoint {
    pub text: String,
    /// Seconds into the episode; null for transcripts without times.
    pub start: Option<f64>,
}

#[derive(Debug, Serialize, Deserialize)]
struct StoredSummary {
    summary: String,
    points: Vec<SummaryPoint>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SummaryStatus {
    /// Nothing to summarise.
    NoTranscript,
    /// Not asked for yet.
    None,
    Running,
    Ready,
    Failed,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct SummaryView {
    pub episode_id: i32,
    pub status: SummaryStatus,
    /// While running, from 0 to 1.
    pub progress: f64,
    pub stage: Option<Stage>,
    /// Why it failed: `stopped`, `unreachable`, `refused`, `timeout` or `failed`.
    pub error: Option<&'static str>,
    pub summary: Option<String>,
    pub points: Vec<SummaryPoint>,
    /// Which transcript it's made from: `generated`, `feed` or `upload` (then only you see it).
    pub source: Option<String>,
}

/// The transcript a summary for this user is made from.
async fn transcript(state: &AppState, user_id: i32, episode_id: i32) -> AppResult<Option<ReadableTranscript>> {
    Ok(state.db_pool.readable_transcripts(user_id, AskScope::Episode(episode_id)).await?.into_iter().next())
}

fn key(t: &ReadableTranscript, user_id: i32) -> JobKey {
    (t.episode_id, (t.source == SOURCE_UPLOAD).then_some(user_id))
}

/// The summary of an episode as this user gets it, or how far it is.
pub async fn summary_view(state: &AppState, user_id: i32, episode_id: i32) -> AppResult<SummaryView> {
    let mut view = SummaryView {
        episode_id,
        status: SummaryStatus::NoTranscript,
        progress: 0.0,
        stage: None,
        error: None,
        summary: None,
        points: Vec::new(),
        source: None,
    };
    let Some(t) = transcript(state, user_id, episode_id).await? else { return Ok(view) };
    let key = key(&t, user_id);
    view.source = Some(t.source);
    if let Some(stored) = state.db_pool.get_summary(episode_id, key.1, &t.version).await? {
        let stored: StoredSummary = serde_json::from_str(&stored)?;
        view.status = SummaryStatus::Ready;
        view.progress = 1.0;
        view.summary = Some(stored.summary);
        view.points = stored.points;
        return Ok(view);
    }
    view.status = SummaryStatus::None;
    if let Some(job) = lock(&state.ask.summaries).get(&key).filter(|j| j.version == t.version) {
        match job.failed {
            Some((failure, at)) if at.elapsed() < KEEP_FAILED => {
                view.status = SummaryStatus::Failed;
                view.error = Some(failure.code());
            }
            Some(_) => {}
            None => {
                view.status = SummaryStatus::Running;
                view.progress = job.progress;
                view.stage = Some(job.stage);
            }
        }
    }
    Ok(view)
}

/// Start summaries of those of `episode_ids` that have a transcript and no summary yet, one after
/// the other. Returns how many were started.
async fn start(state: &AppState, user_id: i32, episode_ids: &[i32]) -> AppResult<usize> {
    let mut wanted = Vec::new();
    for &id in episode_ids {
        let Some(t) = transcript(state, user_id, id).await? else { continue };
        let key = key(&t, user_id);
        let running = lock(&state.ask.summaries).get(&key).is_some_and(|j| j.running() && j.version == t.version);
        if !running && state.db_pool.get_summary(id, key.1, &t.version).await?.is_none() {
            wanted.push((key, t));
        }
    }
    if wanted.is_empty() {
        return Ok(0);
    }
    state.ask.admit(user_id, wanted.len())?;
    {
        let mut jobs = lock(&state.ask.summaries);
        jobs.retain(|_, j| j.failed.is_none_or(|(_, at)| at.elapsed() < KEEP_FAILED));
        // Somebody else may have asked in the meantime.
        wanted.retain(|(key, t)| !jobs.get(key).is_some_and(|j| j.running() && j.version == t.version));
        for (key, t) in &wanted {
            jobs.insert(*key, Job { version: t.version.clone(), progress: 0.0, stage: Stage::Waiting, failed: None });
        }
    }
    let count = wanted.len();
    let state = state.clone();
    tokio::spawn(async move {
        for (key, t) in wanted {
            let began = Instant::now();
            let result = match tokio::time::timeout(SUMMARY_TIMEOUT, summarise(&state, user_id, key, &t)).await {
                Ok(result) => result,
                Err(_) => Err(Failure::Timeout),
            };
            let mut jobs = lock(&state.ask.summaries);
            // A newer transcript's job may have taken this one's place.
            if !jobs.get(&key).is_some_and(|j| j.version == t.version) {
                continue;
            }
            match result {
                Ok(()) => {
                    info!("Summarised episode {} in {:.0}s", key.0, began.elapsed().as_secs_f64());
                    jobs.remove(&key);
                }
                Err(failure) => {
                    info!("Episode {} wasn't summarised: {}", key.0, failure.code());
                    if let Some(job) = jobs.get_mut(&key) {
                        job.failed = Some((failure, Instant::now()));
                    }
                }
            }
        }
    });
    Ok(count)
}

pub async fn start_summary(state: &AppState, user_id: i32, episode_id: i32) -> AppResult<()> {
    if transcript(state, user_id, episode_id).await?.is_none() {
        return Err(AppError::bad_request("This episode has no transcript."));
    }
    start(state, user_id, &[episode_id]).await.map(|_| ())
}

/// The newest unplayed episodes of a podcast, each with its summary as far as there is one.
pub async fn catch_up(state: &AppState, user_id: i32, podcast_id: i32) -> AppResult<Vec<(AskEpisode, SummaryView)>> {
    let ids = state.db_pool.unplayed_episode_ids(user_id, podcast_id, CATCH_UP_EPISODES).await?;
    let mut out = Vec::with_capacity(ids.len());
    let mut episodes = state.db_pool.ask_episodes(user_id, &ids).await?;
    for id in ids {
        let Some(at) = episodes.iter().position(|e| e.episode_id == id) else { continue };
        out.push((episodes.swap_remove(at), summary_view(state, user_id, id).await?));
    }
    Ok(out)
}

pub async fn start_catch_up(state: &AppState, user_id: i32, podcast_id: i32) -> AppResult<usize> {
    let ids = state.db_pool.unplayed_episode_ids(user_id, podcast_id, CATCH_UP_EPISODES).await?;
    start(state, user_id, &ids).await
}

/// Lines `from..to` numbered from 1, for the model.
fn numbered(lines: &[Line]) -> String {
    lines.iter().enumerate().map(|(i, l)| format!("[{}] {}\n", i + 1, quoted(&l.text))).collect()
}

fn cost(text: &str) -> usize {
    estimate_tokens(text) + 4
}

/// `lines` in parts of at most `budget` tokens, at most `max` of them spread evenly.
fn parts(lines: &[Line], budget: usize, max: usize) -> Vec<(usize, usize)> {
    let mut parts = Vec::new();
    let (mut from, mut used) = (0, 0);
    for (i, line) in lines.iter().enumerate() {
        let needs = cost(&line.text);
        if used + needs > budget && i > from {
            parts.push((from, i));
            (from, used) = (i, 0);
        }
        used += needs;
    }
    if from < lines.len() {
        parts.push((from, lines.len()));
    }
    evenly(parts, max)
}

/// At most `max` of `items`, spread evenly from the first to the last.
fn evenly<T: Clone>(items: Vec<T>, max: usize) -> Vec<T> {
    if items.len() <= max || max < 2 {
        return items.into_iter().take(max.max(1)).collect();
    }
    (0..max).map(|i| items[i * (items.len() - 1) / (max - 1)].clone()).collect()
}

async fn summarise(state: &AppState, user_id: i32, key: JobKey, t: &ReadableTranscript) -> Result<(), Failure> {
    let update = |progress: Option<f64>, stage: Stage| {
        if let Some(job) = lock(&state.ask.summaries).get_mut(&key).filter(|j| j.version == t.version) {
            job.progress = progress.unwrap_or(job.progress);
            job.stage = stage;
        }
    };
    let wanted = || lock(&state.ask.summaries).get(&key).is_some_and(|j| j.version == t.version);
    let model = available(state).await.ok_or(Failure::Stopped)?;
    let source = super::load(state, user_id, t).await?.ok_or(Failure::Stopped)?;
    if source.lines.is_empty() {
        return Err(Failure::Failed);
    }
    let budget = model.prompt_tokens.saturating_sub(estimate_tokens(prompts::SUMMARY_SYSTEM) + 150);
    let ask = async |lines: &[Line], whole: bool| {
        let (system, schema) = if whole {
            (prompts::SUMMARY_SYSTEM, prompts::summary_schema())
        } else {
            (prompts::POINTS_SYSTEM, prompts::points_schema())
        };
        chat(state, system, &prompts::lines_prompt(&numbered(lines)), &schema, wanted, |s| update(None, s)).await
    };

    // What the final summary is written from: the transcript, or notes on its parts.
    let mut notes: Vec<Line> = source.lines;
    let total: usize = notes.iter().map(|l| cost(&l.text)).sum();
    if total > budget {
        let ranges = parts(&notes, budget, MAX_PARTS);
        let steps = ranges.len() + 1;
        let mut found: Vec<Line> = Vec::new();
        for (i, (from, to)) in ranges.into_iter().enumerate() {
            let part = &notes[from..to];
            match ask(part, false).await {
                Ok(reply) => {
                    for (text, line) in prompts::read_points(&reply, part.len()).unwrap_or_default() {
                        found.push(Line { start: part[line - 1].start, text });
                    }
                }
                Err(ModelFailure::Fatal(f)) => return Err(f),
                // One part that couldn't be read isn't the end of it.
                Err(_) => {}
            }
            update(Some((i + 1) as f64 / steps as f64), Stage::Reading);
        }
        if found.is_empty() {
            return Err(Failure::Failed);
        }
        let size: usize = found.iter().map(|l| cost(&l.text)).sum();
        let keep = if size > budget { found.len() * budget / size } else { found.len() };
        notes = evenly(found, keep.max(1));
    }
    let reply = ask(&notes, true).await?;
    let (summary, points) = prompts::read_summary(&reply, notes.len()).ok_or(Failure::Failed)?;
    let mut points: Vec<SummaryPoint> =
        points.into_iter().map(|(text, line)| SummaryPoint { text, start: notes[line - 1].start }).collect();
    if points.is_empty() && total > budget {
        points = evenly(notes, MAX_POINTS).into_iter().map(|l| SummaryPoint { text: l.text, start: l.start }).collect();
    }
    let stored = serde_json::to_string(&StoredSummary { summary, points }).map_err(|_| Failure::Failed)?;
    // The transcript may have been replaced or taken away, or AI turned off, while it was read.
    let still = transcript(state, user_id, t.episode_id).await?.is_some_and(|now| now.version == t.version);
    if !still || !state.ai_available.is_enabled() {
        return Err(Failure::Stopped);
    }
    state.db_pool.store_summary(key.0, key.1, &t.version, &stored).await.map_err(|e| {
        warn!("Storing the summary of episode {} failed: {}", key.0, e);
        Failure::Failed
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_transcripts_are_read_in_parts_from_start_to_end() {
        let lines: Vec<Line> = (0..400).map(|i| Line { start: Some(i as f64), text: "word ".repeat(20) }).collect();
        let all = parts(&lines, 1000, 1000);
        assert_eq!(all.first().unwrap().0, 0);
        assert_eq!(all.last().unwrap().1, 400);
        assert!(all.windows(2).all(|w| w[0].1 == w[1].0));
        let some = parts(&lines, 1000, 5);
        assert_eq!(some.len(), 5);
        assert_eq!((some[0], some[4]), (all[0], *all.last().unwrap()));
        assert_eq!(parts(&lines[..1], 1, 5), [(0, 1)], "a line over the budget is still read");
        assert!(parts(&[], 100, 5).is_empty());
    }
}
