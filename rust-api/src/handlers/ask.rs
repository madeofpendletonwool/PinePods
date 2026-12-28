//! Asking about the transcripts of one's podcasts, episode summaries, chapters and recaps, and
//! catching up on a podcast. Every call acts for the user the API key belongs to. While there is no language model
//! to answer (AI off, its container down, none set up) all of it answers 503.

use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    response::Json,
};
use serde::{Deserialize, Serialize};

use crate::{
    database::ask::{AskEpisode, AskScope, StoredQuestion},
    error::{AppError, AppResult},
    handlers::{extract_api_key, require_episode_owner, require_podcast_owner, require_valid_api_key},
    services::chapters,
    services::ask::{self, prompts::Claim, recap::{self, RecapMode, RecapOffer, RecapView}, ChaptersView, NothingFound, Stage, StoredAnswer, SummaryView},
    AppState,
};

/// The caller, once the feature is there for them.
async fn caller(state: &AppState, headers: &HeaderMap) -> AppResult<i32> {
    let api_key = extract_api_key(headers)?;
    require_valid_api_key(state, &api_key).await?;
    let user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    ask::require(state).await?;
    Ok(user_id)
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct AskRequest {
    /// At most 500 characters.
    pub question: String,
    /// Only episodes of this podcast.
    #[serde(default)]
    pub podcast_id: Option<i32>,
    /// Only this episode.
    #[serde(default)]
    pub episode_id: Option<i32>,
    /// The conversation this follows up on.
    #[serde(default)]
    pub thread_id: Option<i32>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct AskStarted {
    pub ask_id: i32,
    pub thread_id: i32,
}

/// Something that was said, backing a claim.
#[derive(Serialize, utoipa::ToSchema)]
pub struct AskSource {
    pub episode_id: i32,
    /// Seconds into the episode; null for transcripts without times.
    pub start: Option<f64>,
    /// Where the words end; null when that isn't known.
    pub end: Option<f64>,
    /// The words of the transcript; empty when the episode isn't one of yours anymore.
    pub text: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct AskAnswer {
    /// The answer, sentence by sentence. Plain text.
    pub claims: Vec<Claim>,
    pub sources: Vec<AskSource>,
    /// The episodes `sources` are from, as far as they are still yours.
    pub episodes: Vec<AskEpisode>,
    /// Why there are no claims.
    pub nothing: Option<NothingFound>,
    /// How many transcripts were searched.
    pub searched: usize,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct AskQuestion {
    pub ask_id: i32,
    pub thread_id: i32,
    pub question: String,
    pub podcast_id: Option<i32>,
    pub episode_id: Option<i32>,
    /// `running`, `done` or `failed`.
    pub status: String,
    /// While running.
    pub stage: Option<Stage>,
    /// Why it failed: `stopped`, `unreachable`, `refused`, `timeout`, `interrupted` or `failed`.
    pub error: Option<String>,
    pub answer: Option<AskAnswer>,
    /// While running, once there is something: moments that match the question (`claims` is empty),
    /// then a draft of the answer that still has to be checked.
    pub so_far: Option<AskAnswer>,
    /// Seconds since 1970.
    pub created_at: i64,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct AskThread {
    pub thread_id: i32,
    pub questions: Vec<AskQuestion>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct AskThreadInfo {
    pub thread_id: i32,
    /// Its first question.
    pub question: String,
    /// How many questions it has.
    pub questions: i64,
    pub podcast_id: Option<i32>,
    pub episode_id: Option<i32>,
    /// The name of the podcast or episode it's about.
    pub about: Option<String>,
    pub created_at: i64,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct AskThreads {
    pub threads: Vec<AskThreadInfo>,
}

#[derive(Deserialize, utoipa::IntoParams)]
pub struct AskPage {
    /// At most 100 (default 30).
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Deserialize, utoipa::IntoParams, utoipa::ToSchema)]
pub struct SummaryRequest {
    pub episode_id: i32,
}

#[derive(Deserialize, utoipa::IntoParams, utoipa::ToSchema)]
pub struct CatchUpRequest {
    pub podcast_id: i32,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct CatchUpEpisode {
    pub episode: AskEpisode,
    pub summary: SummaryView,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct CatchUp {
    /// The newest unplayed episodes, latest first.
    pub episodes: Vec<CatchUpEpisode>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct AskDeleted {
    /// Questions deleted.
    pub deleted: u64,
}

async fn answer_view(state: &AppState, user_id: i32, stored: Option<StoredAnswer>) -> AppResult<Option<AskAnswer>> {
    let Some(stored) = stored else { return Ok(None) };
    let mut ids: Vec<i32> = stored.sources.iter().map(|s| s.episode_id).collect();
    ids.sort_unstable();
    ids.dedup();
    // Someone who lost the podcast since doesn't get to quote it.
    let episodes = state.db_pool.ask_episodes(user_id, &ids).await?;
    let sources = stored
        .sources
        .into_iter()
        .map(|s| {
            let theirs = episodes.iter().any(|e| e.episode_id == s.episode_id);
            AskSource { episode_id: s.episode_id, start: s.start, end: s.end, text: if theirs { s.text } else { String::new() } }
        })
        .collect();
    Ok(Some(AskAnswer { claims: stored.claims, sources, episodes, nothing: stored.nothing, searched: stored.searched }))
}

async fn view(state: &AppState, user_id: i32, q: StoredQuestion) -> AppResult<AskQuestion> {
    let stored = q.answer.as_deref().map(serde_json::from_str::<StoredAnswer>).transpose()?;
    let answer = answer_view(state, user_id, stored).await?;
    let running = q.status == "running";
    let stage = running.then(|| state.ask.stage(q.ask_id)).flatten();
    let so_far = answer_view(state, user_id, running.then(|| state.ask.so_far(q.ask_id)).flatten()).await?;
    Ok(AskQuestion {
        ask_id: q.ask_id,
        thread_id: q.thread_id,
        question: q.question,
        podcast_id: q.podcast_id,
        episode_id: q.episode_id,
        status: q.status,
        stage,
        error: q.error_code,
        answer,
        so_far,
        created_at: q.created_at,
    })
}

#[utoipa::path(
    post,
    path = "/ask",
    tag = "ask",
    summary = "Ask about the transcripts of your podcasts",
    description = "Starts answering in the background; read the answer from `/ask/{ask_id}`. One question at a time per user.",
    request_body = AskRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Being answered", body = AskStarted),
        (status = 400, description = "No question, or a too long one"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "The podcast, episode or conversation isn't yours"),
        (status = 409, description = "Your last question is still being answered"),
        (status = 429, description = "Too many questions in the last hour, or the server is busy"),
        (status = 503, description = "AI is off or has no language model"),
    ),
)]
pub async fn ask(State(state): State<AppState>, headers: HeaderMap, Json(request): Json<AskRequest>) -> Result<Json<AskStarted>, AppError> {
    let user_id = caller(&state, &headers).await?;
    let question = request.question.split_whitespace().collect::<Vec<_>>().join(" ");
    if question.is_empty() {
        return Err(AppError::bad_request("Ask a question."));
    }
    if question.chars().count() > ask::MAX_QUESTION_CHARS {
        return Err(AppError::bad_request(format!("A question can have up to {} characters.", ask::MAX_QUESTION_CHARS)));
    }
    let scope = match (request.episode_id, request.podcast_id) {
        (Some(id), _) => {
            require_episode_owner(&state, user_id, id, false).await?;
            AskScope::Episode(id)
        }
        (None, Some(id)) => {
            require_podcast_owner(&state, user_id, id).await?;
            AskScope::Podcast(id)
        }
        (None, None) => AskScope::Library,
    };
    let (ask_id, thread_id) = ask::start(&state, user_id, request.thread_id, scope, &question).await?;
    Ok(Json(AskStarted { ask_id, thread_id }))
}

#[utoipa::path(
    get,
    path = "/ask/{ask_id}",
    tag = "ask",
    summary = "A question and its answer, once there is one",
    params(("ask_id" = i32, Path, description = "From asking")),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The question", body = AskQuestion),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "Not one of your questions"),
        (status = 503, description = "AI is off or has no language model"),
    ),
)]
pub async fn get_question(State(state): State<AppState>, headers: HeaderMap, Path(ask_id): Path<i32>) -> Result<Json<AskQuestion>, AppError> {
    let user_id = caller(&state, &headers).await?;
    let question = state.db_pool.get_question(user_id, ask_id).await?.ok_or_else(|| AppError::not_found("Question not found"))?;
    Ok(Json(view(&state, user_id, question).await?))
}

#[utoipa::path(
    get,
    path = "/ask/threads",
    tag = "ask",
    summary = "Your earlier conversations, latest first",
    params(AskPage),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The conversations", body = AskThreads),
        (status = 401, description = "Invalid or missing API key"),
        (status = 503, description = "AI is off or has no language model"),
    ),
)]
pub async fn list_threads(State(state): State<AppState>, headers: HeaderMap, Query(page): Query<AskPage>) -> Result<Json<AskThreads>, AppError> {
    let user_id = caller(&state, &headers).await?;
    let stored = state.db_pool.list_threads(user_id, page.limit.unwrap_or(30).clamp(1, 100), page.offset.unwrap_or(0).max(0)).await?;
    let episode_ids: Vec<i32> = stored.iter().filter_map(|t| t.episode_id).collect();
    let podcast_ids: Vec<i32> = stored.iter().filter_map(|t| t.podcast_id).collect();
    let episodes = state.db_pool.ask_episodes(user_id, &episode_ids).await?;
    let podcasts = state.db_pool.ask_podcast_names(user_id, &podcast_ids).await?;
    let threads = stored
        .into_iter()
        .map(|t| AskThreadInfo {
            about: match (t.episode_id, t.podcast_id) {
                (Some(id), _) => episodes.iter().find(|e| e.episode_id == id).map(|e| e.title.clone()),
                (None, Some(id)) => podcasts.iter().find(|(p, _)| *p == id).map(|(_, name)| name.clone()),
                (None, None) => None,
            },
            thread_id: t.thread_id,
            question: t.question,
            questions: t.questions,
            podcast_id: t.podcast_id,
            episode_id: t.episode_id,
            created_at: t.created_at,
        })
        .collect();
    Ok(Json(AskThreads { threads }))
}

#[utoipa::path(
    get,
    path = "/ask/threads/{thread_id}",
    tag = "ask",
    summary = "A conversation: its questions and answers, oldest first",
    params(("thread_id" = i32, Path, description = "The conversation")),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The conversation", body = AskThread),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "Not one of your conversations"),
        (status = 503, description = "AI is off or has no language model"),
    ),
)]
pub async fn get_thread(State(state): State<AppState>, headers: HeaderMap, Path(thread_id): Path<i32>) -> Result<Json<AskThread>, AppError> {
    let user_id = caller(&state, &headers).await?;
    let stored = state.db_pool.get_thread(user_id, thread_id).await?;
    if stored.is_empty() {
        return Err(AppError::not_found("Conversation not found"));
    }
    let mut questions = Vec::with_capacity(stored.len());
    for q in stored {
        questions.push(view(&state, user_id, q).await?);
    }
    Ok(Json(AskThread { thread_id, questions }))
}

#[utoipa::path(
    delete,
    path = "/ask/threads/{thread_id}",
    tag = "ask",
    summary = "Delete a conversation",
    params(("thread_id" = i32, Path, description = "The conversation")),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Deleted; `deleted` is 0 when there was none", body = AskDeleted),
        (status = 401, description = "Invalid or missing API key"),
        (status = 503, description = "AI is off or has no language model"),
    ),
)]
pub async fn delete_thread(State(state): State<AppState>, headers: HeaderMap, Path(thread_id): Path<i32>) -> Result<Json<AskDeleted>, AppError> {
    let user_id = caller(&state, &headers).await?;
    let ids: Vec<i32> = state.db_pool.get_thread(user_id, thread_id).await?.iter().map(|q| q.ask_id).collect();
    let deleted = state.db_pool.delete_threads(user_id, Some(thread_id)).await?;
    state.ask.forget(&ids);
    Ok(Json(AskDeleted { deleted }))
}

#[utoipa::path(
    delete,
    path = "/ask/threads",
    tag = "ask",
    summary = "Delete all your conversations",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Deleted", body = AskDeleted),
        (status = 401, description = "Invalid or missing API key"),
        (status = 503, description = "AI is off or has no language model"),
    ),
)]
pub async fn delete_all_threads(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<AskDeleted>, AppError> {
    let user_id = caller(&state, &headers).await?;
    let deleted = state.db_pool.delete_threads(user_id, None).await?;
    state.ask.forget_user(user_id);
    Ok(Json(AskDeleted { deleted }))
}

#[utoipa::path(
    get,
    path = "/ask/summary",
    tag = "ask",
    summary = "An episode's summary, or how far it is",
    params(SummaryRequest),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The summary", body = SummaryView),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "Not one of your episodes"),
        (status = 503, description = "AI is off or has no language model"),
    ),
)]
pub async fn get_summary(State(state): State<AppState>, headers: HeaderMap, Query(request): Query<SummaryRequest>) -> Result<Json<SummaryView>, AppError> {
    let user_id = caller(&state, &headers).await?;
    require_episode_owner(&state, user_id, request.episode_id, false).await?;
    Ok(Json(ask::summary_view(&state, user_id, request.episode_id).await?))
}

#[utoipa::path(
    post,
    path = "/ask/summary",
    tag = "ask",
    summary = "Summarise an episode from its transcript",
    description = "Made once and kept. One made from a transcript you uploaded is only yours; otherwise everybody with the episode shares it.",
    request_body = SummaryRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Being made, or already there", body = SummaryView),
        (status = 400, description = "The episode has no transcript"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "Not one of your episodes"),
        (status = 429, description = "Too many in the last hour, or the server is busy"),
        (status = 503, description = "AI is off or has no language model"),
    ),
)]
pub async fn start_summary(State(state): State<AppState>, headers: HeaderMap, Json(request): Json<SummaryRequest>) -> Result<Json<SummaryView>, AppError> {
    let user_id = caller(&state, &headers).await?;
    require_episode_owner(&state, user_id, request.episode_id, false).await?;
    ask::start_summary(&state, user_id, request.episode_id).await?;
    Ok(Json(ask::summary_view(&state, user_id, request.episode_id).await?))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct ChaptersRequest {
    pub episode_id: i32,
    /// Replace the ones made before.
    #[serde(default)]
    pub again: bool,
}

#[utoipa::path(
    get,
    path = "/ask/chapters",
    tag = "ask",
    summary = "The chapters made from an episode's transcript, or how far they are",
    description = "Chapters from the feed or the audio file aren't here; `/fetch_podcasting_2_data` has whichever apply.",
    params(SummaryRequest),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = ChaptersView),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "Not one of your episodes"),
        (status = 503, description = "AI is off or has no language model"),
    ),
)]
pub async fn get_chapters(State(state): State<AppState>, headers: HeaderMap, Query(request): Query<SummaryRequest>) -> Result<Json<ChaptersView>, AppError> {
    let user_id = caller(&state, &headers).await?;
    require_episode_owner(&state, user_id, request.episode_id, false).await?;
    Ok(Json(ask::chapters_view(&state, user_id, request.episode_id).await?))
}

#[utoipa::path(
    post,
    path = "/ask/chapters",
    tag = "ask",
    summary = "Make chapters from an episode's transcript",
    description = "For episodes without chapters. Made once and kept. Those made from a transcript you uploaded are only yours; otherwise everybody with the episode shares them.",
    request_body = ChaptersRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Being made, or already there", body = ChaptersView),
        (status = 400, description = "The episode has chapters of its own, no transcript, or one without times"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "Not one of your episodes"),
        (status = 429, description = "Too many in the last hour, or the server is busy"),
        (status = 503, description = "AI is off or has no language model"),
    ),
)]
pub async fn start_chapters(State(state): State<AppState>, headers: HeaderMap, Json(request): Json<ChaptersRequest>) -> Result<Json<ChaptersView>, AppError> {
    let user_id = caller(&state, &headers).await?;
    require_episode_owner(&state, user_id, request.episode_id, false).await?;
    let now = chapters::podcasting_2_data(&state, user_id, request.episode_id).await?;
    if now["chapters_source"].as_str().is_some_and(|s| s != chapters::GENERATED) {
        return Err(AppError::bad_request("This episode has chapters of its own."));
    }
    ask::start_chapters(&state, user_id, request.episode_id, request.again).await?;
    Ok(Json(ask::chapters_view(&state, user_id, request.episode_id).await?))
}

#[derive(Deserialize, utoipa::IntoParams, utoipa::ToSchema)]
pub struct RecapRequest {
    pub episode_id: i32,
    /// Where the user goes on, in whole seconds.
    pub position: i32,
}

#[utoipa::path(
    get,
    path = "/ask/recap_offer",
    tag = "ask",
    summary = "Whether to offer a recap to a user who goes on with an episode",
    description = "By their settings, how long ago they last played it, and whether there's a transcript to make one from. Ask before reporting progress: that ends the break.",
    params(RecapRequest),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = RecapOffer),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "Not one of your episodes"),
        (status = 503, description = "AI is off or has no language model"),
    ),
)]
pub async fn get_recap_offer(State(state): State<AppState>, headers: HeaderMap, Query(request): Query<RecapRequest>) -> Result<Json<RecapOffer>, AppError> {
    let user_id = caller(&state, &headers).await?;
    require_episode_owner(&state, user_id, request.episode_id, false).await?;
    Ok(Json(recap::offer(&state, user_id, request.episode_id, request.position).await?))
}

#[utoipa::path(
    get,
    path = "/ask/recap",
    tag = "ask",
    summary = "The recap of an episode up to where the user left it, or how far it is",
    description = "Recaps are kept for a day.",
    params(RecapRequest),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = RecapView),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "Not one of your episodes"),
        (status = 503, description = "AI is off or has no language model"),
    ),
)]
pub async fn get_recap(State(state): State<AppState>, headers: HeaderMap, Query(request): Query<RecapRequest>) -> Result<Json<RecapView>, AppError> {
    let user_id = caller(&state, &headers).await?;
    require_episode_owner(&state, user_id, request.episode_id, false).await?;
    Ok(Json(recap::view(&state, user_id, request.episode_id, request.position).await?))
}

#[utoipa::path(
    post,
    path = "/ask/recap",
    tag = "ask",
    summary = "Make a recap of an episode up to where the user left it",
    description = "Only the part of the transcript before `position` is used.",
    request_body = RecapRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Being made, or already there", body = RecapView),
        (status = 400, description = "No transcript, or none with times that covers what came before"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "Not one of your episodes"),
        (status = 429, description = "Too many in the last hour, or the server is busy"),
        (status = 503, description = "AI is off or has no language model"),
    ),
)]
pub async fn start_recap(State(state): State<AppState>, headers: HeaderMap, Json(request): Json<RecapRequest>) -> Result<Json<RecapView>, AppError> {
    let user_id = caller(&state, &headers).await?;
    require_episode_owner(&state, user_id, request.episode_id, false).await?;
    recap::start(&state, user_id, request.episode_id, request.position).await?;
    Ok(Json(recap::view(&state, user_id, request.episode_id, request.position).await?))
}

/// When a user is offered recaps.
#[derive(Serialize, utoipa::ToSchema)]
pub struct RecapSettings {
    pub mode: RecapMode,
    /// Only when they haven't played the episode for this many days.
    pub after_days: i32,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct UpdateRecapSettings {
    /// Left out, it stays as it is.
    #[serde(default)]
    pub mode: Option<RecapMode>,
    /// 1, 3, 7 or 14. Left out, it stays as it is.
    #[serde(default)]
    pub after_days: Option<i32>,
}

/// The settings are there whether or not the feature is.
async fn settings_user(state: &AppState, headers: &HeaderMap) -> AppResult<i32> {
    let api_key = extract_api_key(headers)?;
    require_valid_api_key(state, &api_key).await?;
    state.db_pool.get_user_id_from_api_key(&api_key).await
}

#[utoipa::path(
    get,
    path = "/ask/recap_settings",
    tag = "ask",
    summary = "When you're offered recaps of episodes you go on with",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = RecapSettings),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_recap_settings(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<RecapSettings>, AppError> {
    let user_id = settings_user(&state, &headers).await?;
    let (mode, after_days) = state.db_pool.recap_settings(user_id).await?;
    Ok(Json(RecapSettings { mode, after_days }))
}

#[utoipa::path(
    post,
    path = "/ask/recap_settings",
    tag = "ask",
    summary = "Change when you're offered recaps",
    request_body = UpdateRecapSettings,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The settings as stored", body = RecapSettings),
        (status = 400, description = "Not one of the numbers of days to choose from"),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn update_recap_settings(State(state): State<AppState>, headers: HeaderMap, Json(request): Json<UpdateRecapSettings>) -> Result<Json<RecapSettings>, AppError> {
    let user_id = settings_user(&state, &headers).await?;
    if request.after_days.is_some_and(|d| !recap::AFTER_DAYS.contains(&d)) {
        return Err(AppError::bad_request("Choose 1, 3, 7 or 14 days."));
    }
    let (mode, after_days) = state.db_pool.recap_settings(user_id).await?;
    let (mode, after_days) = (request.mode.unwrap_or(mode), request.after_days.unwrap_or(after_days));
    state.db_pool.set_recap_settings(user_id, mode, after_days).await?;
    Ok(Json(RecapSettings { mode, after_days }))
}

async fn catch_up_view(state: &AppState, user_id: i32, podcast_id: i32) -> AppResult<Json<CatchUp>> {
    let episodes = ask::catch_up(state, user_id, podcast_id).await?;
    Ok(Json(CatchUp { episodes: episodes.into_iter().map(|(episode, summary)| CatchUpEpisode { episode, summary }).collect() }))
}

#[utoipa::path(
    get,
    path = "/ask/catch_up",
    tag = "ask",
    summary = "The newest unplayed episodes of a podcast with their summaries",
    params(CatchUpRequest),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Up to five episodes", body = CatchUp),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "Not one of your podcasts"),
        (status = 503, description = "AI is off or has no language model"),
    ),
)]
pub async fn get_catch_up(State(state): State<AppState>, headers: HeaderMap, Query(request): Query<CatchUpRequest>) -> Result<Json<CatchUp>, AppError> {
    let user_id = caller(&state, &headers).await?;
    require_podcast_owner(&state, user_id, request.podcast_id).await?;
    catch_up_view(&state, user_id, request.podcast_id).await
}

#[utoipa::path(
    post,
    path = "/ask/catch_up",
    tag = "ask",
    summary = "Summarise the newest unplayed episodes of a podcast",
    request_body = CatchUpRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Being made, as far as they aren't there already", body = CatchUp),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "Not one of your podcasts"),
        (status = 429, description = "Too many in the last hour, or the server is busy"),
        (status = 503, description = "AI is off or has no language model"),
    ),
)]
pub async fn start_catch_up(State(state): State<AppState>, headers: HeaderMap, Json(request): Json<CatchUpRequest>) -> Result<Json<CatchUp>, AppError> {
    let user_id = caller(&state, &headers).await?;
    require_podcast_owner(&state, user_id, request.podcast_id).await?;
    ask::start_catch_up(&state, user_id, request.podcast_id).await?;
    catch_up_view(&state, user_id, request.podcast_id).await
}
