// Playing a podcast's video episodes without their picture.

use axum::{
    extract::{Path, State},
    http::HeaderMap,
    response::Json,
};
use serde::{Deserialize, Serialize};

use crate::{
    error::{AppError, AppResult},
    handlers::{extract_api_key, require_valid_api_key},
    AppState,
};

async fn caller(state: &AppState, headers: &HeaderMap) -> AppResult<i32> {
    let api_key = extract_api_key(headers)?;
    require_valid_api_key(state, &api_key).await?;
    state.db_pool.get_user_id_from_api_key(&api_key).await
}

#[derive(Serialize, Deserialize, utoipa::ToSchema)]
pub struct PodcastAudioOnly {
    /// Video episodes play without their picture.
    pub audio_only: bool,
}

#[utoipa::path(
    get,
    path = "/podcast/{podcast_id}/audio_only",
    tag = "podcasts",
    summary = "Whether a podcast's video episodes play as audio only",
    params(("podcast_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = PodcastAudioOnly),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "No such podcast"),
    ),
)]
pub async fn get_podcast_audio_only(
    State(state): State<AppState>,
    Path(podcast_id): Path<i32>,
    headers: HeaderMap,
) -> Result<Json<PodcastAudioOnly>, AppError> {
    let user_id = caller(&state, &headers).await?;
    let audio_only = state
        .db_pool
        .get_podcast_audio_only(podcast_id, user_id)
        .await?
        .ok_or_else(|| AppError::not_found("Podcast not found"))?;
    Ok(Json(PodcastAudioOnly { audio_only }))
}

#[utoipa::path(
    put,
    path = "/podcast/{podcast_id}/audio_only",
    tag = "podcasts",
    summary = "Play a podcast's video episodes as audio only",
    description = "Players show no picture for this podcast's video episodes. Episodes downloaded to the server can be streamed as sound alone with `audio_only` on `/stream/{episode_id}`; others are still downloaded from the feed's host as video.",
    params(("podcast_id" = i32, Path)),
    request_body = PodcastAudioOnly,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = PodcastAudioOnly),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "No such podcast"),
    ),
)]
pub async fn set_podcast_audio_only(
    State(state): State<AppState>,
    Path(podcast_id): Path<i32>,
    headers: HeaderMap,
    Json(request): Json<PodcastAudioOnly>,
) -> Result<Json<PodcastAudioOnly>, AppError> {
    let user_id = caller(&state, &headers).await?;
    if !state.db_pool.set_podcast_audio_only(podcast_id, user_id, request.audio_only).await? {
        return Err(AppError::not_found("Podcast not found"));
    }
    Ok(Json(request))
}
