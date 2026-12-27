//! Chapters for episodes that come without: made from the transcript when somebody asks, or as
//! episodes are transcribed when an admin turned that on. Shared and kept like summaries. The model
//! names the line a chapter starts at, so its time is always one from the transcript.

use std::time::Instant;

use serde::Serialize;
use tracing::{info, warn};

use super::jobs::JobState;
use super::passages::Line;
use super::prompts;
use super::summary::{cost, evenly, key, numbered, parts, transcript, SummaryStatus};
use super::{available, chat, lock, Failure, ModelFailure, Stage};
use crate::database::ask::ReadableTranscript;
use crate::error::{AppError, AppResult};
use crate::services::chapters::{Chapter, GENERATED};
use crate::services::language_model::estimate_tokens;
use crate::services::{ai_settings, chapters};
use crate::AppState;

/// Parts of a long transcript the model reads one by one. Longer ones are thinned out to fit.
const MAX_PARTS: usize = 20;
/// At most one chapter per this many seconds, within these limits.
const SECONDS_PER_CHAPTER: f64 = 180.0;
const CHAPTERS: (usize, usize) = (3, 20);
/// Transcripts older than this aren't divided unasked, so turning that on doesn't start on
/// everything there is.
const DUE_DAYS: i64 = 2;

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct ChaptersView {
    pub episode_id: i32,
    pub status: SummaryStatus,
    /// While running, from 0 to 1.
    pub progress: f64,
    pub stage: Option<Stage>,
    /// Why it failed: `stopped`, `unreachable`, `refused`, `timeout` or `failed`.
    pub error: Option<&'static str>,
    pub chapters: Vec<Chapter>,
    /// The episode has some from its feed or audio file, which are shown instead.
    pub has_own: bool,
}

/// The chapters made for this user's copy of an episode, or how far they are.
pub async fn chapters_view(state: &AppState, user_id: i32, episode_id: i32) -> AppResult<ChaptersView> {
    let mut view = ChaptersView {
        episode_id,
        status: SummaryStatus::NoTranscript,
        progress: 0.0,
        stage: None,
        error: None,
        chapters: Vec::new(),
        has_own: chapters::has_own(&state.db_pool, user_id, episode_id).await?,
    };
    let Some(t) = transcript(state, user_id, episode_id).await? else { return Ok(view) };
    view.status = SummaryStatus::None;
    // Before looking for stored ones: a job that ends in between has stored them by then.
    match state.ask.chapters.state(key(&t, user_id), &t.version) {
        // Made again: the ones there are stay until then.
        Some(JobState::Running { progress, stage }) => {
            (view.status, view.progress, view.stage) = (SummaryStatus::Running, progress, Some(stage));
            return Ok(view);
        }
        Some(JobState::Failed(failure)) => {
            (view.status, view.error) = (SummaryStatus::Failed, Some(failure.code()));
            return Ok(view);
        }
        None => {}
    }
    if let Some(made) = chapters::generated(&state.db_pool, user_id, episode_id, &t.version).await? {
        (view.status, view.progress, view.chapters) = (SummaryStatus::Ready, 1.0, made);
    }
    Ok(view)
}

/// Start making chapters. `again` replaces the ones made before.
pub async fn start_chapters(state: &AppState, user_id: i32, episode_id: i32, again: bool) -> AppResult<()> {
    let Some(t) = transcript(state, user_id, episode_id).await? else {
        return Err(AppError::bad_request("This episode has no transcript."));
    };
    let key = key(&t, user_id);
    if state.ask.chapters.is_running(key, &t.version)
        || (!again && chapters::generated(&state.db_pool, user_id, episode_id, &t.version).await?.is_some())
    {
        return Ok(());
    }
    if !super::load(state, user_id, &t).await?.is_some_and(|s| s.lines.iter().any(|l| l.start.is_some())) {
        return Err(AppError::bad_request("This episode's transcript has no times to make chapters from."));
    }
    state.ask.admit(user_id, 1)?;
    if state.ask.chapters.claim(key, &t.version) {
        let state = state.clone();
        tokio::spawn(async move { run(&state, user_id, &t).await });
    }
    Ok(())
}

/// Make chapters for the episodes transcribed lately that have none, if an admin turned that on.
pub async fn run_due(state: &AppState) -> AppResult<()> {
    if !ai_settings::auto_defaults(&state.db_pool).await.auto_chapters || available(state).await.is_none() {
        return Ok(());
    }
    let since = chrono::Utc::now().naive_utc() - chrono::Duration::days(DUE_DAYS);
    for (episode_id, user_id) in state.db_pool.episodes_to_divide(since).await? {
        let Some(t) = transcript(state, user_id, episode_id).await? else { continue };
        let key = key(&t, user_id);
        if lock(&state.ask.chapters_tried).contains(&t.version)
            || chapters::generated(&state.db_pool, user_id, episode_id, &t.version).await?.is_some()
            || !state.ask.chapters.claim(key, &t.version)
        {
            continue;
        }
        let result = run(state, user_id, &t).await;
        // Without the model there's no point in going on; the next run tries again.
        if matches!(result, Err(Failure::Unreachable | Failure::Stopped)) {
            return Ok(());
        }
        lock(&state.ask.chapters_tried).insert(t.version);
    }
    Ok(())
}

/// A job that was claimed, from start to end.
async fn run(state: &AppState, user_id: i32, t: &ReadableTranscript) -> Result<(), Failure> {
    let began = Instant::now();
    let result = make(state, user_id, t).await;
    match &result {
        Ok(()) => info!("Made chapters for episode {} in {:.0}s", t.episode_id, began.elapsed().as_secs_f64()),
        Err(failure) => info!("No chapters were made for episode {}: {}", t.episode_id, failure.code()),
    }
    state.ask.chapters.finish(key(t, user_id), &t.version, result);
    result
}

/// A chapter the model suggested: its title and start.
type Found = (String, f64);

async fn make(state: &AppState, user_id: i32, t: &ReadableTranscript) -> Result<(), Failure> {
    let key = key(t, user_id);
    let jobs = &state.ask.chapters;
    let wanted = || jobs.wanted(key, &t.version);
    let on_stage = |stage| jobs.update(key, &t.version, None, stage);
    let model = available(state).await.ok_or(Failure::Stopped)?;
    let source = super::load(state, user_id, t).await?.ok_or(Failure::Stopped)?;
    let mut lines: Vec<Line> = source.lines.into_iter().filter(|l| l.start.is_some()).collect();
    let length = lines.last().and_then(|l| l.start).ok_or(Failure::Failed)?;
    let most = most_chapters(length);

    let budget = model.prompt_tokens.saturating_sub(estimate_tokens(prompts::CHAPTERS_SYSTEM) + 250).max(1);
    let total: usize = lines.iter().map(|l| cost(&l.text)).sum();
    // A little less than what fits, as parts are never quite full.
    let room = budget * MAX_PARTS * 9 / 10;
    if total > room {
        let keep = (lines.len() * room / total).max(2);
        lines = evenly(lines, keep);
    }
    let ranges = parts(&lines, budget, usize::MAX);
    let whole = ranges.len() == 1;
    let steps = ranges.len();
    let mut found: Vec<Found> = Vec::new();
    for (i, (from, to)) in ranges.into_iter().enumerate() {
        let part = &lines[from..to];
        // One more than its share: subjects aren't spread evenly.
        let limit = if whole { most } else { (share(part) + 1).min(CHAPTERS.1) };
        let mut prompt = format!("Give at most {limit} chapters, spread over all {} lines.\n\n", part.len());
        if let Some((title, _)) = found.last() {
            prompt.push_str(&format!(
                "This is a later part of the episode. The chapter before it is \"{title}\": if that goes on at first, start \
                 with the next subject.\n\n"
            ));
        }
        prompt.push_str(&prompts::lines_prompt(&numbered(part)));
        match chat(state, prompts::CHAPTERS_SYSTEM, &prompt, &prompts::chapters_schema(limit), wanted, on_stage).await {
            Ok(reply) => {
                for (title, line) in prompts::read_chapters(&reply, part.len()).unwrap_or_default() {
                    found.push((title, part[line - 1].start.unwrap_or_default()));
                }
            }
            Err(ModelFailure::Fatal(f)) => return Err(f),
            // One part that couldn't be read isn't the end of it.
            Err(_) => {}
        }
        jobs.update(key, &t.version, Some((i + 1) as f64 / steps as f64), Stage::Reading);
    }

    let found = fewest_gaps(spaced(found, length), most);
    if found.len() < 2 {
        return Err(Failure::Failed);
    }
    let made: Vec<Chapter> = found.into_iter().map(|(title, start)| Chapter { start: start as i64, title }).collect();
    let json = serde_json::to_string(&made).map_err(|_| Failure::Failed)?;
    // The transcript may have been replaced or taken away, or AI turned off, while it was read.
    let still = transcript(state, user_id, t.episode_id).await?.is_some_and(|now| now.version == t.version);
    if !still || !state.ai_available.is_enabled() {
        return Err(Failure::Stopped);
    }
    state.db_pool.store_chapters(key.0, key.1, GENERATED, &t.version, &json).await.map_err(|e| {
        warn!("Storing the chapters of episode {} failed: {}", key.0, e);
        Failure::Failed
    })
}

/// The chapters a part gets by its length.
fn share(part: &[Line]) -> usize {
    let at = |l: Option<&Line>| l.and_then(|l| l.start).unwrap_or_default();
    ((at(part.last()) - at(part.first())) / SECONDS_PER_CHAPTER).ceil().max(0.0) as usize
}

fn most_chapters(length: f64) -> usize {
    ((length / SECONDS_PER_CHAPTER) as usize).clamp(CHAPTERS.0, CHAPTERS.1)
}

/// In order, without repeated titles and those that follow another too closely. One near the start begins at 0,
/// and one just before the end isn't worth it.
fn spaced(mut found: Vec<Found>, length: f64) -> Vec<Found> {
    let gap = (length / 30.0).clamp(20.0, 120.0);
    found.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mut out: Vec<Found> = Vec::new();
    for (title, start) in found {
        let repeated = out.iter().any(|(other, _)| other.eq_ignore_ascii_case(&title));
        if !repeated && out.last().is_none_or(|(_, at)| start - at >= gap) {
            out.push((title, start));
        }
    }
    if out.len() > 1 && out.last().is_some_and(|(_, start)| length - start < gap) {
        out.pop();
    }
    if let Some(first) = out.first_mut().filter(|(_, start)| *start < gap) {
        first.1 = 0.0;
    }
    out
}

/// At most `most`, dropping the ones closest behind another first. Asking the model which to keep
/// left small ones with long stretches without any.
fn fewest_gaps(mut found: Vec<Found>, most: usize) -> Vec<Found> {
    while found.len() > most.max(1) {
        let gap = |i: usize| found[i].1 - found[i - 1].1;
        let closest = (1..found.len()).min_by(|a, b| gap(*a).total_cmp(&gap(*b))).unwrap_or(1);
        found.remove(closest);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(starts: &[f64]) -> Vec<Found> {
        starts.iter().map(|s| (format!("At {s}"), *s)).collect()
    }

    fn starts(found: &[Found]) -> Vec<f64> {
        found.iter().map(|f| f.1).collect()
    }

    #[test]
    fn chapters_keep_their_distance() {
        let hour = 3600.0;
        assert_eq!(starts(&spaced(found(&[900.0, 45.0, 60.0, 950.0, 1100.0]), hour)), [0.0, 900.0, 1100.0]);
        assert_eq!(starts(&spaced(found(&[400.0, 900.0]), hour)), [400.0, 900.0], "a late first chapter stays where it is");
        assert_eq!(starts(&spaced(found(&[0.0, 900.0, 3550.0]), hour)), [0.0, 900.0], "none just before the end");
        let same = vec![("Bread".to_string(), 0.0), ("Cars".to_string(), 900.0), ("bread".to_string(), 1800.0)];
        assert_eq!(starts(&spaced(same, hour)), [0.0, 900.0]);
    }

    #[test]
    fn long_episodes_get_more_chapters_up_to_a_limit() {
        assert_eq!([300.0, 1800.0, 30_000.0].map(most_chapters), [3, 10, 20]);
        assert_eq!(starts(&fewest_gaps(found(&[0.0, 500.0, 600.0, 1500.0]), 3)), [0.0, 500.0, 1500.0]);
    }
}
