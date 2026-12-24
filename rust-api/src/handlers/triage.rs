// Keeping unwanted episodes out of the way: hiding episodes, leaving a podcast out of the main
// feed, and marking a back catalogue as completed. Every call acts for the API key's user.

use axum::{
    extract::{Path, State},
    http::HeaderMap,
    response::Json,
};
use serde::{Deserialize, Serialize};

use crate::{
    error::AppError,
    handlers::{
        inbox::{caller, refs, EpisodeRef},
        require_podcast_owner,
    },
    AppState,
};

#[derive(Deserialize, utoipa::ToSchema)]
pub struct HideEpisodesRequest {
    pub episodes: Vec<EpisodeRef>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct EpisodesChanged {
    /// How many episodes changed.
    pub changed: u64,
}

#[utoipa::path(
    post,
    path = "/episodes/hide",
    tag = "episodes",
    summary = "Hide episodes",
    description = "For episodes the user won't listen to. They leave the feed, the queue, the inbox, smart playlists, unplayed counts and RSS feeds, without counting as completed. `/podcast_episodes` lists them with `filter=hidden`. Episodes that aren't the user's are skipped.",
    request_body = HideEpisodesRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = EpisodesChanged),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn hide_episodes(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<HideEpisodesRequest>,
) -> Result<Json<EpisodesChanged>, AppError> {
    let user_id = caller(&state, &headers).await?;
    let changed = state.db_pool.hide_episodes(user_id, &refs(&request.episodes)?).await?;
    Ok(Json(EpisodesChanged { changed }))
}

#[utoipa::path(
    post,
    path = "/episodes/unhide",
    tag = "episodes",
    summary = "Show hidden episodes again",
    request_body = HideEpisodesRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = EpisodesChanged),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn unhide_episodes(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<HideEpisodesRequest>,
) -> Result<Json<EpisodesChanged>, AppError> {
    let user_id = caller(&state, &headers).await?;
    let changed = state.db_pool.unhide_episodes(user_id, &refs(&request.episodes)?).await?;
    Ok(Json(EpisodesChanged { changed }))
}

#[derive(Serialize, Deserialize, utoipa::ToSchema)]
pub struct PodcastFeed {
    /// The podcast's episodes show in the main feed.
    pub feed: bool,
}

#[utoipa::path(
    get,
    path = "/podcast/{podcast_id}/feed",
    tag = "podcasts",
    summary = "Whether a podcast's episodes show in the main feed",
    params(("podcast_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = PodcastFeed),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "No such podcast"),
    ),
)]
pub async fn get_podcast_feed(
    State(state): State<AppState>,
    Path(podcast_id): Path<i32>,
    headers: HeaderMap,
) -> Result<Json<PodcastFeed>, AppError> {
    let user_id = caller(&state, &headers).await?;
    let feed = state
        .db_pool
        .get_podcast_feed_enabled(podcast_id, user_id)
        .await?
        .ok_or_else(|| AppError::not_found("Podcast not found"))?;
    Ok(Json(PodcastFeed { feed }))
}

#[utoipa::path(
    put,
    path = "/podcast/{podcast_id}/feed",
    tag = "podcasts",
    summary = "Show a podcast in the main feed or leave it out",
    description = "A podcast left out is still refreshed. Its episodes stay out of the feed, the recent episodes on the home page, the RSS feed of all podcasts, and smart playlists that cover every podcast (except episodes already started). The inbox and notifications have their own settings.",
    params(("podcast_id" = i32, Path)),
    request_body = PodcastFeed,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = PodcastFeed),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "No such podcast"),
    ),
)]
pub async fn set_podcast_feed(
    State(state): State<AppState>,
    Path(podcast_id): Path<i32>,
    headers: HeaderMap,
    Json(request): Json<PodcastFeed>,
) -> Result<Json<PodcastFeed>, AppError> {
    let user_id = caller(&state, &headers).await?;
    require_podcast_owner(&state, user_id, podcast_id).await?;
    state.db_pool.set_podcast_feed_enabled(podcast_id, user_id, request.feed).await?;
    Ok(Json(request))
}

#[derive(Deserialize, Default, utoipa::ToSchema)]
pub struct CompletePodcastRequest {
    /// Only episodes published before this day (`YYYY-MM-DD`, in the user's timezone). Without
    /// it, every episode.
    pub before: Option<chrono::NaiveDate>,
    /// Only count the episodes; change nothing.
    #[serde(default)]
    pub preview: bool,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct PodcastCompleted {
    /// How many episodes were marked, or would be with `preview`.
    pub changed: u64,
    /// Only with `preview`: how many of their server downloads "delete downloads when finished"
    /// would delete about an hour later. 0 when that setting is off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub downloads_deleted: Option<u64>,
}

#[utoipa::path(
    post,
    path = "/podcast/{podcast_id}/complete",
    tag = "podcasts",
    summary = "Mark a podcast's episodes as completed",
    description = "Covers the whole podcast, however many episodes it has. Hidden episodes and ones already completed are left as they are. They count as finished in statistics and Rewind, but add no listening time.",
    params(("podcast_id" = i32, Path)),
    request_body = CompletePodcastRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "How many episodes were marked, or would be with `preview`", body = PodcastCompleted),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "No such podcast"),
    ),
)]
pub async fn complete_podcast(
    State(state): State<AppState>,
    Path(podcast_id): Path<i32>,
    headers: HeaderMap,
    Json(request): Json<CompletePodcastRequest>,
) -> Result<Json<PodcastCompleted>, AppError> {
    let user_id = caller(&state, &headers).await?;
    require_podcast_owner(&state, user_id, podcast_id).await?;
    let done = state.db_pool.complete_podcast(user_id, podcast_id, request.before, request.preview).await?;
    Ok(Json(PodcastCompleted { changed: done.changed, downloads_deleted: done.downloads_deleted }))
}
