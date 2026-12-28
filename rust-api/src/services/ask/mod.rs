//! Asking questions about the transcripts of a user's podcasts, and summaries, chapters and recaps
//! of episodes.
//!
//! Exists only while there is a language model to answer with ([`available`]); without one the
//! endpoints refuse and running work stops. What a user may ask about is what they may read (see
//! `database::ask`). The model gets excerpts and returns text: it has no tools, and only the lines
//! it was sent can be cited. Questions, transcripts and answers are never logged.

mod chapters;
mod jobs;
pub mod passages;
pub mod prompts;
pub mod recap;
mod summary;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Semaphore;
use tracing::{info, warn};

use crate::database::ask::{AskScope, NewQuestion, ReadableTranscript};
use crate::error::{AppError, AppResult};
use crate::services::language_model::{self, estimate_tokens, LanguageModel, ModelError};
use crate::services::semantic;
use crate::AppState;
use passages::{CitedLine, Excerpts, Finder, Source, Term};
use prompts::{Claim, Turn};

pub use chapters::{chapters_view, run_due as make_due_chapters, start_chapters, ChaptersView};
pub use summary::{catch_up, start_catch_up, start_summary, summary_view, SummaryPoint, SummaryStatus, SummaryView};

pub const MAX_QUESTION_CHARS: usize = 500;
/// Earlier questions of a conversation the model hears about.
const TURNS: usize = 3;
/// Transcripts looked through for passages, most promising first.
const MAX_TRANSCRIPTS: usize = 200;
/// Transcripts looked through for a first impression, before the model has suggested other words.
const FIRST_TRANSCRIPTS: usize = 30;
/// Passages looked for by meaning, on top of those with the words of the question; and at most this
/// many of one episode, unless the question is about one.
const ALIKE: (usize, usize) = (40, 4);
/// Matches shown while the answer is being written: episodes, and moments of each.
const SHOWN_MATCHES: (usize, usize) = (5, 2);
/// For one chat, from its turn on. Waiting for others doesn't count.
const CHAT_TIMEOUT: Duration = Duration::from_secs(20 * 60);
const HOUR: Duration = Duration::from_secs(3600);
/// Questions, summaries, chapters and recaps one user can start in an hour (`ASK_LIMIT_PER_HOUR`, 0 for no limit).
const DEFAULT_PER_HOUR: usize = 40;
/// Questions, summaries, chapters and recaps running or waiting on the whole server.
const MAX_WAITING: usize = 25;

/// A question being answered.
struct Running {
    /// None once the answer is about to be stored.
    user: Option<i32>,
    stage: Stage,
    so_far: Option<StoredAnswer>,
}

/// Work in progress, and the limits on it.
pub struct AskJobs {
    /// What each running question is doing, by id. One that's gone from here isn't wanted anymore.
    questions: Mutex<HashMap<i32, Running>>,
    summaries: jobs::Jobs,
    chapters: jobs::Jobs,
    recaps: jobs::Jobs,
    /// Finished recaps, one per user and episode.
    recaps_kept: Mutex<HashMap<jobs::JobKey, recap::Kept>>,
    /// Versions of transcripts that were divided into chapters without being asked, or couldn't be.
    chapters_tried: Mutex<HashSet<String>>,
    started: Mutex<HashMap<i32, VecDeque<Instant>>>,
    /// One chat at a time on this server's own model, a few on a remote one. Taken per chat, so a
    /// question gets its turn in the middle of a long summary.
    local: Semaphore,
    remote: Semaphore,
}

impl Default for AskJobs {
    fn default() -> Self {
        Self {
            questions: Mutex::default(),
            summaries: jobs::Jobs::default(),
            chapters: jobs::Jobs::default(),
            recaps: jobs::Jobs::default(),
            recaps_kept: Mutex::default(),
            chapters_tried: Mutex::default(),
            started: Mutex::default(),
            local: Semaphore::new(1),
            remote: Semaphore::new(3),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What a question is waiting for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    /// Another job has the model.
    Waiting,
    /// Looking through the transcripts.
    Searching,
    /// The model is reading the excerpts.
    Reading,
    /// The model is writing the answer.
    Writing,
    /// The model is comparing its answer with what was said.
    Checking,
}

impl Stage {
    fn from_status(status: &str) -> Self {
        match status {
            "queued" => Stage::Waiting,
            "writing" => Stage::Writing,
            _ => Stage::Reading,
        }
    }
}

/// Why a question, a summary, chapters or a recap failed; clients translate the code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// AI was turned off, or the question was deleted.
    Stopped,
    Unreachable,
    /// The remote server refused the request: its key, model or balance.
    Refused,
    Timeout,
    Failed,
}

impl Failure {
    pub fn code(self) -> &'static str {
        match self {
            Failure::Stopped => "stopped",
            Failure::Unreachable => "unreachable",
            Failure::Refused => "refused",
            Failure::Timeout => "timeout",
            Failure::Failed => "failed",
        }
    }
}

impl From<AppError> for Failure {
    fn from(e: AppError) -> Self {
        warn!("Asking about transcripts failed: {}", e);
        Failure::Failed
    }
}

/// The model questions are answered with, or None when there is nothing to ask: AI is off, its
/// container is missing or down, or no language model is set up. The one check for the feature.
pub async fn available(state: &AppState) -> Option<LanguageModel> {
    if state.config.demo.enabled {
        return None;
    }
    language_model::current(&state.ai_available, &state.db_pool).await
}

/// Refuse the request while the feature doesn't exist.
pub async fn require(state: &AppState) -> AppResult<LanguageModel> {
    available(state).await.ok_or_else(|| AppError::service_unavailable("Not available."))
}

fn per_hour() -> usize {
    std::env::var("ASK_LIMIT_PER_HOUR").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(DEFAULT_PER_HOUR)
}

impl AskJobs {
    /// Count `n` new jobs for `user`, unless that's more than `limit` in an hour.
    fn take_slots(&self, user: i32, n: usize, limit: usize, now: Instant) -> bool {
        let mut started = lock(&self.started);
        started.retain(|_, times| {
            while times.front().is_some_and(|t| now.duration_since(*t) >= HOUR) {
                times.pop_front();
            }
            !times.is_empty()
        });
        let times = started.entry(user).or_default();
        if limit > 0 && times.len() + n > limit {
            return false;
        }
        times.extend(std::iter::repeat_n(now, n));
        true
    }

    fn waiting(&self) -> usize {
        lock(&self.questions).len() + self.summaries.running() + self.chapters.running() + self.recaps.running()
    }

    fn admit(&self, user: i32, n: usize) -> AppResult<()> {
        if self.waiting() + n > MAX_WAITING {
            return Err(AppError::too_many_requests("The server is busy with other questions. Try again in a few minutes."));
        }
        if !self.take_slots(user, n, per_hour(), Instant::now()) {
            return Err(AppError::too_many_requests("You've asked a lot in the last hour. Try again later."));
        }
        Ok(())
    }

    /// What a question is doing, while it runs.
    pub fn stage(&self, ask_id: i32) -> Option<Stage> {
        lock(&self.questions).get(&ask_id).map(|q| q.stage)
    }

    /// What has been found for a question, while it runs: matching moments, then a draft of the answer.
    pub fn so_far(&self, ask_id: i32) -> Option<StoredAnswer> {
        lock(&self.questions).get(&ask_id).and_then(|q| q.so_far.clone())
    }

    fn show(&self, ask_id: i32, so_far: StoredAnswer) {
        if let Some(q) = lock(&self.questions).get_mut(&ask_id) {
            q.so_far = Some(so_far);
        }
    }

    /// The answer is about to be stored: whoever sees it can ask the next question.
    fn settle(&self, ask_id: i32) {
        if let Some(q) = lock(&self.questions).get_mut(&ask_id) {
            q.user = None;
        }
    }

    fn set_stage(&self, ask_id: i32, stage: Stage) {
        if let Some(q) = lock(&self.questions).get_mut(&ask_id) {
            q.stage = stage;
        }
    }

    /// Stop working on questions that were deleted.
    pub fn forget(&self, ask_ids: &[i32]) {
        lock(&self.questions).retain(|id, _| !ask_ids.contains(id));
    }

    pub fn forget_user(&self, user_id: i32) {
        lock(&self.questions).retain(|_, q| q.user != Some(user_id));
    }
}

/// One chat with the model there is now, once it's this one's turn. Stops when AI is turned off or
/// `wanted` says nobody needs the reply.
async fn chat(
    state: &AppState,
    system: &str,
    user: &str,
    schema: &Value,
    wanted: impl Fn() -> bool,
    on_stage: impl Fn(Stage),
) -> Result<String, ModelFailure> {
    let model = available(state).await.ok_or(ModelFailure::Fatal(if state.ai_available.is_enabled() {
        Failure::Unreachable
    } else {
        Failure::Stopped
    }))?;
    let gate = if model.remote { &state.ask.remote } else { &state.ask.local };
    let work = async {
        let _turn = match gate.try_acquire() {
            Ok(turn) => turn,
            Err(_) => {
                on_stage(Stage::Waiting);
                gate.acquire().await.map_err(|_| ModelFailure::Fatal(Failure::Failed))?
            }
        };
        on_stage(Stage::Reading);
        let reply = model.chat(&state.ai_available, system, user, schema, |s| on_stage(Stage::from_status(s)));
        let reply = tokio::time::timeout(CHAT_TIMEOUT, reply).await.unwrap_or(Err(ModelError::Timeout));
        reply.map_err(|e| match e {
            ModelError::Unreachable => ModelFailure::Fatal(Failure::Unreachable),
            ModelError::Timeout => ModelFailure::Fatal(Failure::Timeout),
            ModelError::Refused(_) => ModelFailure::Fatal(Failure::Refused),
            ModelError::TooLong => ModelFailure::TooLong,
            ModelError::Failed => ModelFailure::NoReply,
        })
    };
    let stopped = async {
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if !state.ai_available.is_enabled() || !wanted() {
                return;
            }
        }
    };
    tokio::select! {
        result = work => result,
        _ = stopped => Err(ModelFailure::Fatal(Failure::Stopped)),
    }
}

/// A chat that failed, and whether trying differently makes sense.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModelFailure {
    TooLong,
    NoReply,
    Fatal(Failure),
}

impl From<ModelFailure> for Failure {
    fn from(e: ModelFailure) -> Self {
        match e {
            ModelFailure::Fatal(f) => f,
            _ => Failure::Failed,
        }
    }
}

/// A line of a transcript an answer cites.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredSource {
    pub episode_id: i32,
    pub start: Option<f64>,
    /// Missing in older answers.
    #[serde(default)]
    pub end: Option<f64>,
    pub text: String,
}

/// Why there is no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum NothingFound {
    /// None of the episodes asked about has a transcript.
    NoTranscripts,
    /// The transcripts don't answer it.
    NoAnswer,
}

/// An answer as it's stored: every claim backed by lines that were really said.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredAnswer {
    pub claims: Vec<Claim>,
    pub sources: Vec<StoredSource>,
    /// Set when there are no claims.
    pub nothing: Option<NothingFound>,
    /// Transcripts it was looked for in.
    pub searched: usize,
}

impl StoredAnswer {
    fn nothing(why: NothingFound, searched: usize) -> Self {
        Self { claims: Vec::new(), sources: Vec::new(), nothing: Some(why), searched }
    }

    fn of(claims: Vec<Claim>, lines: Vec<CitedLine>, searched: usize) -> Self {
        let sources = lines.into_iter().map(|l| StoredSource { episode_id: l.episode_id, start: l.start, end: l.end, text: l.text }).collect();
        Self { claims, sources, nothing: None, searched }
    }
}

/// Take a question and start answering it. Returns its id and its conversation's.
pub async fn start(state: &AppState, user_id: i32, thread_id: Option<i32>, scope: AskScope, question: &str) -> AppResult<(i32, i32)> {
    let mut turns = Vec::new();
    if let Some(thread_id) = thread_id {
        let earlier = state.db_pool.get_thread(user_id, thread_id).await?;
        if earlier.is_empty() {
            return Err(AppError::not_found("Conversation not found"));
        }
        for q in earlier.iter().rev().take(TURNS).rev() {
            let Some(answer) = q.answer.as_deref().and_then(|a| serde_json::from_str::<StoredAnswer>(a).ok()) else { continue };
            let answer = answer.claims.iter().map(|c| c.text.as_str()).collect::<Vec<_>>().join(" ");
            turns.push(Turn { question: q.question.clone(), answer });
        }
    }
    let busy = || AppError::conflict("Your last question is still being answered.");
    if lock(&state.ask.questions).values().any(|q| q.user == Some(user_id)) {
        return Err(busy());
    }
    state.ask.admit(user_id, 1)?;
    let (ask_id, thread_id) = state.db_pool.add_question(&NewQuestion { user_id, thread_id, scope, question }).await?;
    let raced = {
        let mut questions = lock(&state.ask.questions);
        let raced = questions.values().any(|q| q.user == Some(user_id));
        if !raced {
            questions.insert(ask_id, Running { user: Some(user_id), stage: Stage::Searching, so_far: None });
        }
        raced
    };
    if raced {
        state.db_pool.finish_question(ask_id, None, Some(Failure::Stopped.code())).await?;
        return Err(busy());
    }
    let (state, question) = (state.clone(), question.to_string());
    tokio::spawn(async move {
        let began = Instant::now();
        let result = answer(&state, ask_id, user_id, scope, &question, &turns).await;
        state.ask.settle(ask_id);
        let stored = match &result {
            Ok(answer) => {
                info!("Answered a question in {:.0}s ({} claims)", began.elapsed().as_secs_f64(), answer.claims.len());
                match serde_json::to_string(answer) {
                    Ok(json) => state.db_pool.finish_question(ask_id, Some(&json), None).await,
                    Err(e) => Err(e.into()),
                }
            }
            Err(failure) => {
                info!("A question wasn't answered: {}", failure.code());
                state.db_pool.finish_question(ask_id, None, Some(failure.code())).await
            }
        };
        if let Err(e) = stored {
            warn!("Storing the answer to a question failed: {}", e);
        }
        state.ask.forget(&[ask_id]);
    });
    Ok((ask_id, thread_id))
}

/// Add the passages closest in meaning to the question, if that can be looked up.
async fn add_alike(
    state: &AppState,
    user_id: i32,
    transcripts: &[ReadableTranscript],
    finder: &mut Finder,
    question: &str,
    one_episode: bool,
) -> AppResult<()> {
    let ids: Vec<i32> = transcripts.iter().map(|t| t.transcript_id).collect();
    let (keep, each) = ALIKE;
    let hits = semantic::alike(state, &ids, question, keep, if one_episode { keep } else { each }).await;
    if hits.is_empty() {
        return Ok(());
    }
    let by_id: HashMap<i32, &ReadableTranscript> = transcripts.iter().map(|t| (t.transcript_id, t)).collect();
    let (mut sources, mut alike, mut loaded) = (Vec::new(), Vec::new(), HashSet::new());
    for hit in hits {
        let Some(t) = by_id.get(&hit.transcript_id) else { continue };
        if !finder.has(t.episode_id) && loaded.insert(t.episode_id) {
            sources.extend(load(state, user_id, t).await?);
        }
        alike.push((t.episode_id, hit.passage));
    }
    finder.merge_alike(sources, &alike);
    Ok(())
}

async fn load(state: &AppState, user_id: i32, t: &ReadableTranscript) -> AppResult<Option<Source>> {
    let Some((text, segments)) = state.db_pool.readable_transcript_text(user_id, t.transcript_id).await? else { return Ok(None) };
    let lines = tokio::task::spawn_blocking(move || passages::lines(segments.as_deref(), text.as_deref()))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?;
    Ok(Some(Source { episode_id: t.episode_id, title: t.title.clone(), podcast: t.podcast.clone(), date: t.date.clone(), lines }))
}

/// The excerpts a question can be answered from.
enum Found {
    /// All of one episode.
    Episode(Source),
    Passages { finder: Finder, one_episode: bool },
}

impl Found {
    fn excerpts(&self, budget: usize) -> Excerpts {
        match self {
            Found::Episode(source) => passages::overview(source, budget),
            Found::Passages { finder, one_episode } => finder.best(budget, *one_episode),
        }
    }
}

async fn answer(
    state: &AppState,
    ask_id: i32,
    user_id: i32,
    scope: AskScope,
    question: &str,
    turns: &[Turn],
) -> Result<StoredAnswer, Failure> {
    let model = available(state).await.ok_or(Failure::Stopped)?;
    let wanted = || state.ask.stage(ask_id).is_some();
    let on_stage = |stage| state.ask.set_stage(ask_id, stage);
    let transcripts = state.db_pool.readable_transcripts(user_id, scope).await?;
    if transcripts.is_empty() {
        return Ok(StoredAnswer::nothing(NothingFound::NoTranscripts, 0));
    }
    let searched = transcripts.len();
    let budget = model.prompt_tokens.saturating_sub(estimate_tokens(prompts::ANSWER_SYSTEM) + estimate_tokens(question) + 150);

    let one_episode = match (scope, transcripts.as_slice()) {
        (AskScope::Episode(_), [t]) => load(state, user_id, t).await?,
        _ => None,
    };
    let fits = one_episode.as_ref().is_some_and(|s| s.lines.iter().map(|l| estimate_tokens(&l.text) + 4).sum::<usize>() < budget);

    // Ask for other words to look for, and what a follow-up refers to. Not needed when the model
    // gets to read everything anyway.
    let (mut standalone, mut suggested) = (question.to_string(), Vec::new());
    if !fits || !turns.is_empty() {
        let prompt = prompts::search_prompt(question, turns);
        let schema = prompts::search_schema();
        let suggest = chat(state, prompts::SEARCH_SYSTEM, &prompt, &schema, wanted, |s| {
            on_stage(if s == Stage::Waiting { s } else { Stage::Searching })
        });
        // Meanwhile, what the question's own words find.
        let first = async {
            let terms = passages::terms(question, &[]);
            if one_episode.is_some() || !turns.is_empty() || terms.is_empty() {
                return;
            }
            match search(state, user_id, scope, &transcripts, terms, FIRST_TRANSCRIPTS).await {
                Ok(finder) => show_matches(state, ask_id, &finder, searched),
                Err(e) => warn!("A first look through the transcripts failed: {}", e),
            }
        };
        match tokio::join!(suggest, first).0 {
            Ok(reply) => {
                if let Some((rewritten, terms)) = prompts::read_search(&reply) {
                    suggested = terms;
                    // Only a follow-up needs rewriting.
                    if let (Some(rewritten), false) = (rewritten, turns.is_empty()) {
                        standalone = rewritten;
                    }
                }
            }
            Err(ModelFailure::Fatal(f)) => return Err(f),
            Err(_) => {}
        }
    }
    on_stage(Stage::Searching);
    let terms = passages::terms(&standalone, &suggested);
    let mut found = match one_episode {
        Some(source) if fits => Found::Episode(source),
        Some(source) => {
            let mut finder = Finder::new(terms.clone(), passages::rarities_within(&source, &terms));
            finder.add(source.clone());
            // "What was this about?" names nothing to look for: read a bit of everything.
            if finder.is_empty() { Found::Episode(source) } else { Found::Passages { finder, one_episode: true } }
        }
        None => Found::Passages { finder: search(state, user_id, scope, &transcripts, terms, MAX_TRANSCRIPTS).await?, one_episode: false },
    };
    if let Found::Passages { finder, one_episode } = &mut found {
        // Those found by meaning aren't shown yet: there are always some, about the question or not.
        show_matches(state, ask_id, finder, searched);
        add_alike(state, user_id, &transcripts, finder, &standalone, *one_episode).await?;
    }

    let mut excerpts = found.excerpts(budget);
    if excerpts.is_empty() {
        return Ok(StoredAnswer::nothing(NothingFound::NoAnswer, searched));
    }
    let ask = async |excerpts: &Excerpts| {
        let prompt = prompts::answer_prompt(&standalone, excerpts);
        chat(state, prompts::ANSWER_SYSTEM, &prompt, &prompts::answer_schema(), wanted, on_stage).await
    };
    let reply = match ask(&excerpts).await {
        Err(ModelFailure::TooLong) => {
            excerpts = found.excerpts(budget / 2);
            ask(&excerpts).await
        }
        other => other,
    }?;
    let (claims, cited) = prompts::read_answer(&reply, &excerpts).ok_or(Failure::Failed)?;
    if claims.is_empty() {
        return Ok(StoredAnswer::nothing(NothingFound::NoAnswer, searched));
    }
    state.ask.show(ask_id, StoredAnswer::of(claims.clone(), cited.clone(), searched));
    // Small models like to make something of lines that merely share a word with the question.
    let prompt = prompts::check_prompt(&standalone, &claims, &cited, &excerpts);
    let check = chat(state, prompts::CHECK_SYSTEM, &prompt, &prompts::check_schema(claims.len()), wanted, |s| {
        on_stage(if s == Stage::Waiting { s } else { Stage::Checking })
    })
    .await;
    let (claims, cited) = match check {
        Ok(reply) => prompts::drop_off(&reply, claims, cited),
        Err(ModelFailure::Fatal(f)) => return Err(f),
        Err(_) => (claims, cited),
    };
    if claims.is_empty() {
        return Ok(StoredAnswer::nothing(NothingFound::NoAnswer, searched));
    }
    Ok(StoredAnswer::of(claims, cited, searched))
}

fn show_matches(state: &AppState, ask_id: i32, finder: &Finder, searched: usize) {
    let (episodes, each) = SHOWN_MATCHES;
    let moments = finder.moments(episodes, each);
    if !moments.is_empty() {
        state.ask.show(ask_id, StoredAnswer::of(Vec::new(), moments, searched));
    }
}

/// Look through the `limit` transcripts most likely to have something on `terms`.
async fn search(
    state: &AppState,
    user_id: i32,
    scope: AskScope,
    transcripts: &[ReadableTranscript],
    terms: Vec<Term>,
    limit: usize,
) -> AppResult<Finder> {
    let known: HashSet<i32> = transcripts.iter().map(|t| t.transcript_id).collect();
    let mut rarities = Vec::with_capacity(terms.len());
    let mut scores: HashMap<i32, f64> = HashMap::new();
    for term in &terms {
        let ids: Vec<i32> =
            state.db_pool.transcripts_with_term(user_id, scope, term).await?.into_iter().filter(|id| known.contains(id)).collect();
        let rarity = passages::rarity(ids.len(), known.len());
        rarities.push(rarity);
        for id in ids {
            *scores.entry(id).or_default() += term.weight * rarity;
        }
    }
    // An episode named after the subject is about it.
    for t in transcripts {
        let in_title = passages::count_terms(&format!("{} {}", t.title, t.podcast), &terms);
        let bonus: f64 = in_title.iter().zip(&terms).zip(&rarities).filter(|((n, _), _)| **n > 0).map(|((_, t), r)| t.weight * r).sum();
        if bonus > 0.0 {
            *scores.entry(t.transcript_id).or_default() += bonus;
        }
    }
    // Newest first among equals, as `transcripts` is.
    let mut best: Vec<&ReadableTranscript> = transcripts.iter().filter(|t| scores.contains_key(&t.transcript_id)).collect();
    best.sort_by(|a, b| scores[&b.transcript_id].total_cmp(&scores[&a.transcript_id]));
    let mut finder = Finder::new(terms, rarities);
    for t in best.into_iter().take(limit) {
        if let Some(source) = load(state, user_id, t).await? {
            finder = tokio::task::spawn_blocking(move || {
                finder.add(source);
                finder
            })
            .await
            .map_err(|e| AppError::internal(e.to_string()))?;
        }
    }
    Ok(finder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_user_has_a_limit_per_hour() {
        let jobs = AskJobs::default();
        let now = Instant::now();
        assert!(jobs.take_slots(1, 2, 3, now));
        assert!(!jobs.take_slots(1, 2, 3, now), "would be four");
        assert!(jobs.take_slots(1, 1, 3, now));
        assert!(jobs.take_slots(2, 3, 3, now), "another user has their own");
        assert!(!jobs.take_slots(1, 1, 3, now + HOUR / 2));
        assert!(jobs.take_slots(1, 3, 3, now + HOUR));
        assert!(jobs.take_slots(1, 100, 0, now + HOUR), "0 is no limit");
    }
}
