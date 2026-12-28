//! "Where was I?": what was said in an episode up to where the user left it, for when they come
//! back to it after a break. Only lines that end before that place are ever read, so a recap can't
//! give away what's next. Made for one user and one place, and kept in memory for a while.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tracing::info;

use super::jobs::{JobKey, JobState};
use super::passages::{self, Line};
use super::prompts;
use super::summary::{cost, evenly, numbered, transcript, SummaryPoint, SummaryStatus};
use super::{available, chat, lock, Failure, Stage};
use crate::database::ask::ReadableTranscript;
use crate::error::{AppError, AppResult};
use crate::services::ad_detection;
use crate::services::language_model::estimate_tokens;
use crate::AppState;

/// Less than this heard is easily remembered, or played again.
const MIN_HEARD: i32 = 300;
/// Too close to the end to bother.
const MIN_LEFT: i32 = 120;
/// What came right before the break is read in full, the rest is skimmed.
const RECENT: f64 = 300.0;
/// Another copy of the audio can have shorter ads: stay this far behind.
const OTHER_COPY: f64 = 120.0;
const KEEP: Duration = Duration::from_secs(24 * 3600);
const MAX_KEPT: usize = 500;

/// Breaks a user can choose from, in days.
pub const AFTER_DAYS: [i32; 4] = [1, 3, 7, 14];
const DAY: i64 = 24 * 3600;

/// When a recap is offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum RecapMode {
    Off,
    /// Offer one; it's made when the user says so.
    Ask,
    /// Make one right away.
    Auto,
}

impl RecapMode {
    pub fn as_str(self) -> &'static str {
        match self {
            RecapMode::Off => "off",
            RecapMode::Ask => "ask",
            RecapMode::Auto => "auto",
        }
    }

    pub fn parse(mode: &str) -> Self {
        match mode {
            "off" => RecapMode::Off,
            "auto" => RecapMode::Auto,
            _ => RecapMode::Ask,
        }
    }
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct RecapOffer {
    /// Whether to offer a recap now.
    pub offer: bool,
    /// `auto`: make it without asking first.
    pub mode: RecapMode,
    /// Whole days since the episode was last played.
    pub days: i64,
}

/// What was said so far.
#[derive(Debug, Clone, Default)]
pub struct Recap {
    earlier: Option<String>,
    recent: String,
    moments: Vec<SummaryPoint>,
}

/// A finished recap and what it was made from.
pub struct Kept {
    version: String,
    recap: Recap,
    at: Instant,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct RecapView {
    pub episode_id: i32,
    /// Where the episode was left, in seconds. Nothing after it is used.
    pub position: i32,
    pub status: SummaryStatus,
    pub stage: Option<Stage>,
    /// Why it failed: `stopped`, `unreachable`, `refused`, `timeout` or `failed`.
    pub error: Option<&'static str>,
    /// What the episode was about until shortly before; null when that's all there was.
    pub earlier: Option<String>,
    /// What was being talked about last.
    pub recent: Option<String>,
    /// Moments to go back to.
    pub moments: Vec<SummaryPoint>,
}

fn key(user_id: i32, episode_id: i32) -> JobKey {
    (episode_id, Some(user_id))
}

fn version(t: &ReadableTranscript, position: i32) -> String {
    format!("{}@{position}", t.version)
}

/// Whether a user who goes on with an episode at `position` should be offered a recap. Has to be
/// asked before the new listening is reported, as that ends the break.
pub async fn offer(state: &AppState, user_id: i32, episode_id: i32, position: i32) -> AppResult<RecapOffer> {
    let (mode, after_days) = state.db_pool.recap_settings(user_id).await?;
    let mut offer = RecapOffer { offer: false, mode, days: 0 };
    if mode == RecapMode::Off || position < MIN_HEARD {
        return Ok(offer);
    }
    let Some(last) = state.db_pool.last_played(user_id, episode_id).await? else { return Ok(offer) };
    offer.days = last.seconds_ago / DAY;
    if last.completed || last.seconds_ago < i64::from(after_days) * DAY || (last.duration > 0 && last.duration - position < MIN_LEFT) {
        return Ok(offer);
    }
    offer.offer = heard(state, user_id, episode_id, position).await?.is_some_and(|(_, lines)| !lines.is_empty());
    Ok(offer)
}

/// The transcript's lines from before `position`. None without a transcript this user may read.
async fn heard(state: &AppState, user_id: i32, episode_id: i32, position: i32) -> AppResult<Option<(ReadableTranscript, Vec<Line>)>> {
    let Some(t) = transcript(state, user_id, episode_id).await? else { return Ok(None) };
    let Some((_, segments)) = state.db_pool.readable_transcript_text(user_id, t.transcript_id).await? else { return Ok(None) };
    let mut until = f64::from(position);
    if ad_detection::ad_audio_match(&state.db_pool, user_id, episode_id).await.download == "mismatch" {
        until -= OTHER_COPY;
    }
    let lines = tokio::task::spawn_blocking(move || passages::lines_until(segments.as_deref(), until))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?;
    Ok(Some((t, lines)))
}

/// The recap for this place in the episode, or how far it is.
pub async fn view(state: &AppState, user_id: i32, episode_id: i32, position: i32) -> AppResult<RecapView> {
    let mut view = RecapView {
        episode_id,
        position,
        status: SummaryStatus::NoTranscript,
        stage: None,
        error: None,
        earlier: None,
        recent: None,
        moments: Vec::new(),
    };
    let Some(t) = transcript(state, user_id, episode_id).await? else { return Ok(view) };
    let (key, version) = (key(user_id, episode_id), version(&t, position));
    view.status = SummaryStatus::None;
    match state.ask.recaps.state(key, &version) {
        Some(JobState::Running { stage, .. }) => (view.status, view.stage) = (SummaryStatus::Running, Some(stage)),
        Some(JobState::Failed(failure)) => (view.status, view.error) = (SummaryStatus::Failed, Some(failure.code())),
        None => {}
    }
    if let Some(recap) = lock(&state.ask.recaps_kept).get(&key).filter(|k| k.version == version).map(|k| k.recap.clone()) {
        (view.status, view.stage, view.error) = (SummaryStatus::Ready, None, None);
        (view.earlier, view.recent, view.moments) = (recap.earlier, Some(recap.recent), recap.moments);
    }
    Ok(view)
}

/// Start making a recap, unless it's there or on its way.
pub async fn start(state: &AppState, user_id: i32, episode_id: i32, position: i32) -> AppResult<()> {
    let Some((t, lines)) = heard(state, user_id, episode_id, position).await? else {
        return Err(AppError::bad_request("This episode has no transcript."));
    };
    if lines.is_empty() {
        return Err(AppError::bad_request("The transcript doesn't say what came before this."));
    }
    let (key, version) = (key(user_id, episode_id), version(&t, position));
    if state.ask.recaps.is_running(key, &version) || lock(&state.ask.recaps_kept).get(&key).is_some_and(|k| k.version == version) {
        return Ok(());
    }
    state.ask.admit(user_id, 1)?;
    if state.ask.recaps.claim(key, &version) {
        let state = state.clone();
        tokio::spawn(async move {
            let began = Instant::now();
            let result = make(&state, key, &version, lines).await;
            // It may have been unsubscribed from, or its transcript replaced, while it was read.
            let still = transcript(&state, user_id, episode_id).await.ok().flatten().is_some_and(|now| now.version == t.version);
            let result = match result {
                Ok(recap) if still && state.ask.recaps.wanted(key, &version) => {
                    keep(&state, key, &version, recap);
                    info!("Made a recap of episode {} in {:.0}s", episode_id, began.elapsed().as_secs_f64());
                    Ok(())
                }
                Ok(_) => Err(Failure::Stopped),
                Err(failure) => {
                    info!("No recap was made of episode {}: {}", episode_id, failure.code());
                    Err(failure)
                }
            };
            state.ask.recaps.finish(key, &version, result);
        });
    }
    Ok(())
}

fn keep(state: &AppState, key: JobKey, version: &str, recap: Recap) {
    let mut kept = lock(&state.ask.recaps_kept);
    kept.retain(|_, k| k.at.elapsed() < KEEP);
    if kept.len() >= MAX_KEPT {
        if let Some(oldest) = kept.iter().min_by_key(|(_, k)| k.at).map(|(key, _)| *key) {
            kept.remove(&oldest);
        }
    }
    kept.insert(key, Kept { version: version.to_string(), recap, at: Instant::now() });
}

/// What the model gets to read in one go: a skim of what came first, and all of the last minutes.
/// Returns the number of lines in the first group.
fn chosen(lines: Vec<Line>, budget: usize) -> (Vec<Line>, usize) {
    let size = |lines: &[Line]| lines.iter().map(|l| cost(&l.text)).sum::<usize>();
    if size(&lines) <= budget {
        let from = recent_from(&lines, usize::MAX);
        return (lines, from);
    }
    let from = recent_from(&lines, budget * 3 / 5);
    let mut earlier = lines;
    let recent = earlier.split_off(from);
    let left = budget.saturating_sub(size(&recent));
    let total = size(&earlier);
    if total > left {
        let keep = earlier.len() * left / total;
        // Lines differ in length: a few less than would fit on average.
        earlier = if keep < 2 { Vec::new() } else { evenly(earlier, (keep * 9 / 10).max(2)) };
    }
    let split = earlier.len();
    earlier.extend(recent);
    (earlier, split)
}

/// Where the last minutes start, going back at most `budget` tokens.
fn recent_from(lines: &[Line], budget: usize) -> usize {
    let end = lines.last().and_then(|l| l.end).unwrap_or_default();
    let (mut from, mut used) = (lines.len(), 0);
    while from > 0 {
        let line = &lines[from - 1];
        used += cost(&line.text);
        if from < lines.len() && (used > budget || line.start.unwrap_or_default() < end - RECENT) {
            break;
        }
        from -= 1;
    }
    from
}

async fn make(state: &AppState, key: JobKey, version: &str, lines: Vec<Line>) -> Result<Recap, Failure> {
    let model = available(state).await.ok_or(Failure::Stopped)?;
    let budget = model.prompt_tokens.saturating_sub(estimate_tokens(prompts::RECAP_SYSTEM) + 250).max(1);
    let (lines, split) = chosen(lines, budget);
    let prompt = prompts::recap_prompt(&numbered(&lines), split);
    let wanted = || state.ask.recaps.wanted(key, version);
    let on_stage = |stage| state.ask.recaps.update(key, version, None, stage);
    let reply = chat(state, prompts::RECAP_SYSTEM, &prompt, &prompts::recap_schema(split > 0), wanted, on_stage).await?;
    let (earlier, recent, moments) = prompts::read_recap(&reply, lines.len()).ok_or(Failure::Failed)?;
    let mut moments: Vec<SummaryPoint> = moments.into_iter().map(|(text, line)| SummaryPoint { text, start: lines[line - 1].start }).collect();
    moments.sort_by(|a, b| a.start.unwrap_or_default().total_cmp(&b.start.unwrap_or_default()));
    // Small models repeat themselves.
    let mut said = HashSet::new();
    moments.retain(|m| said.insert(m.text.to_lowercase()));
    moments.dedup_by(|a, b| a.start == b.start);
    Ok(Recap { earlier: earlier.filter(|_| split > 0), recent, moments })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn talk(minutes: usize) -> Vec<Line> {
        let at = |i: usize| Some(i as f64 * 15.0);
        (0..minutes * 4).map(|i| Line { start: at(i), end: at(i + 1), text: "word ".repeat(40) }).collect()
    }

    #[test]
    fn nothing_from_after_the_break_is_read() {
        let read = |json: &str, until: f64| passages::lines_until(Some(json), until).iter().map(|l| l.text.clone()).collect::<Vec<_>>().join(" ");
        let said = r#"[{"start":0,"end":40,"text":"One."},{"start":40,"end":99,"text":"Two."},{"start":99,"end":130,"text":"Three."}]"#;
        assert_eq!(read(said, 99.0), "One. Two.");
        assert_eq!(read(said, 98.0), "One.", "it was still being said, however few words it is");
        let no_ends = r#"[{"start":0,"text":"One."},{"start":40,"text":"Two."},{"start":99,"text":"Three."}]"#;
        assert_eq!(read(no_ends, 99.0), "One. Two.");
        assert_eq!(read(no_ends, 9999.0), "One. Two.", "the last one might go on");
        let long = format!(r#"[{{"start":0,"end":3600,"text":"{}"}}]"#, "Everything at once. ".repeat(200));
        assert_eq!(read(&long, 1800.0), "", "there's no telling which words came before");
        assert!(passages::lines_until(None, 1800.0).is_empty());
    }

    #[test]
    fn the_last_minutes_are_read_in_full_and_the_rest_is_skimmed() {
        let size = |lines: &[Line]| lines.iter().map(|l| cost(&l.text)).sum::<usize>();
        let (all, split) = chosen(talk(30), 1_000_000);
        assert_eq!((all.len(), split), (120, 100), "everything fits: the last five minutes are the recent part");
        let (all, split) = chosen(talk(5), 1_000_000);
        assert_eq!((all.len(), split), (20, 0));

        let (some, split) = chosen(talk(60), 2000);
        assert!(size(&some) <= 2000);
        assert_eq!(some[0].start, Some(0.0));
        assert_eq!(some.last().unwrap().end, Some(3600.0));
        let recent = &some[split..];
        assert!(split > 5 && recent.len() > split);
        assert!(recent.windows(2).all(|w| w[0].end == w[1].start), "without gaps");
        let (one, split) = chosen(talk(60), 1);
        assert_eq!((one.len(), split), (1, 0), "at least the last line");
    }
}
