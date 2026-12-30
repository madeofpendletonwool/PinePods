use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    response::Json,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tracing::{debug, info, warn};

use crate::services::media::MediaRef;
use crate::{
    error::AppError,
    handlers::{extract_api_key, validate_api_key, require_valid_api_key, check_user_access, require_episode_owner},
    AppState,
};

#[derive(Serialize, Deserialize, Debug, Clone, utoipa::ToSchema)]
#[allow(non_snake_case)]
pub struct Episode {
    pub podcastid: i32,
    pub podcastname: String,
    pub episodetitle: String,
    pub episodepubdate: String,
    pub episodedescription: String,
    pub episodeartwork: String,
    pub episodeurl: String,
    pub episodeduration: i32,
    pub listenduration: Option<i32>,
    pub episodeid: i32,
    pub completed: bool,
    pub saved: bool,
    pub queued: bool,
    pub downloaded: bool,
    pub is_youtube: bool,
    pub is_video: bool,
}

// Separate struct for downloaded episodes that exactly matches Python implementation
#[derive(Serialize, Deserialize, Debug, Clone, utoipa::ToSchema)]
#[allow(non_snake_case)]
pub struct DownloadedEpisode {
    pub podcastid: i32,
    pub podcastname: String,
    pub artworkurl: Option<String>,
    pub episodeid: i32,
    pub episodetitle: String,
    pub episodepubdate: String,
    pub episodedescription: String,
    pub episodeartwork: Option<String>,
    pub episodeurl: String,
    pub episodeduration: i32,
    pub podcastindexid: Option<i32>,
    pub websiteurl: Option<String>,
    pub downloadedlocation: String,
    pub listenduration: Option<i32>,
    pub completed: bool,
    pub saved: bool,
    pub queued: bool,
    pub downloaded: bool,  // Always true for downloaded episodes
    pub is_youtube: bool,
    pub is_video: bool,
}

// Response struct for downloaded episodes
#[derive(Serialize, Deserialize, Debug, utoipa::ToSchema)]
pub struct DownloadedEpisodesResponse {
    pub downloaded_episodes: Vec<DownloadedEpisode>,
}

#[derive(Serialize, Deserialize, Debug, Clone, utoipa::ToSchema)]
pub struct PodcastDownloadSummary {
    pub podcastid: i32,
    pub podcastname: String,
    pub artworkurl: Option<String>,
    pub episode_count: i64,
    /// Bytes on disk for this podcast's matching downloads (0 when sizes weren't recorded).
    #[serde(default)]
    pub total_size: i64,
}

#[derive(Serialize, Deserialize, Debug, utoipa::ToSchema)]
pub struct PodcastDownloadSummaryResponse {
    pub podcasts: Vec<PodcastDownloadSummary>,
}

#[derive(Serialize, Deserialize, Debug, utoipa::ToSchema)]
pub struct DownloadedEpisodesPage {
    pub episodes: Vec<DownloadedEpisode>,
    pub total: i64,
}

// Separate struct for podcast_episodes endpoint that matches frontend expectations
#[derive(Serialize, Deserialize, Debug, Clone, utoipa::ToSchema)]
#[allow(non_snake_case)]
pub struct PodcastEpisode {
    pub podcastname: String,
    #[serde(rename = "Episodetitle")]
    pub episodetitle: String,
    #[serde(rename = "Episodepubdate")]
    pub episodepubdate: String,
    #[serde(rename = "Episodedescription")]
    pub episodedescription: String,
    #[serde(rename = "Episodeartwork")]
    pub episodeartwork: String,
    #[serde(rename = "Episodeurl")]
    pub episodeurl: String,
    #[serde(rename = "Episodeduration")]
    pub episodeduration: i32,
    #[serde(rename = "Listenduration")]
    pub listenduration: Option<i32>,
    #[serde(rename = "Episodeid")]
    pub episodeid: i32,
    #[serde(rename = "Completed")]
    pub completed: bool,
    pub saved: bool,
    pub queued: bool,
    pub downloaded: bool,
    pub is_youtube: bool,
    pub is_video: bool,
    /// The user hid the episode; only returned with the `hidden` filter.
    #[serde(default)]
    pub hidden: bool,
    /// With a search: 0 when every term is in the title, 1 when some are, 2 when it matched on
    /// the description alone. Results come in this order. Absent without a search.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub match_rank: Option<i32>,
    /// Whether ad detection has run for the episode (false for videos).
    #[serde(default)]
    pub ads_detected: bool,
    /// Ad ranges detection found, skipped or not.
    #[serde(default)]
    pub ads_found: i32,
    /// Ad ranges the user's player skips (active or confirmed for them).
    #[serde(default)]
    pub ad_count: i32,
    /// Seconds those skipped ranges cover.
    #[serde(default)]
    pub ad_seconds: f64,
    /// Ad ranges waiting for the user to confirm or deny them.
    #[serde(default)]
    pub ads_pending: i32,
    /// Length of the analyzed audio copy, when a transcript recorded it.
    #[serde(default)]
    pub audio_duration: Option<f64>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct PodcastEpisodesResponse {
    pub episodes: Vec<PodcastEpisode>,
    pub total: i64,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct EpisodesResponse {
    pub episodes: Vec<Episode>,
    pub total: i64,
}

#[derive(Deserialize, Default, utoipa::IntoParams)]
pub struct FeedQueryParams {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub since: Option<String>, // ISO-8601 e.g. "2026-05-01T00:00:00"
}

#[derive(Deserialize, Default, utoipa::IntoParams)]
pub struct ListQueryParams {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub sort_by: Option<String>,    // "date" | "duration" | "title" (downloads also: "downloaded")
    pub sort_order: Option<String>, // "asc" | "desc"
    pub filter: Option<String>,     // "all" | "completed" | "in_progress" (downloads also: "unplayed")
    pub search: Option<String>,     // free-text term, matched against title and podcast name
}

#[derive(Serialize, Deserialize, Debug, Clone, utoipa::ToSchema)]
pub struct PodcastValues {
    pub pod_title: String,
    pub pod_artwork: String,
    pub pod_author: String,
    pub categories: HashMap<String, String>,
    pub pod_description: String,
    pub pod_episode_count: i32,
    pub pod_feed_url: String,
    pub pod_website: String,
    pub pod_explicit: bool,
    pub user_id: i32,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct AddPodcastRequest {
    pub podcast_values: PodcastValues,
    pub podcast_index_id: Option<i64>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct PodcastStatusResponse {
    pub success: bool,
    pub podcast_id: i32,
    pub first_episode_id: i32,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct RemovePodcastRequest {
    pub user_id: i32,
    pub podcast_name: String,
    pub podcast_url: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct RemovePodcastIdRequest {
    pub user_id: i32,
    pub podcast_id: i32,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct RemovePodcastResponse {
    pub success: bool,
}

// Request struct for update_podcast_info - matches edit podcast functionality
#[derive(Deserialize, utoipa::ToSchema)]
pub struct UpdatePodcastInfoRequest {
    pub user_id: i32,
    pub podcast_id: i32,
    pub feed_url: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub podcast_name: Option<String>,
    pub description: Option<String>,
    pub author: Option<String>,
    pub artwork_url: Option<String>,
    pub website_url: Option<String>,
    pub podcast_index_id: Option<i64>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct UpdatePodcastInfoResponse {
    pub success: bool,
    pub message: String,
}

// Query struct for get_podcast_details - matches Python endpoint
#[derive(Deserialize, utoipa::IntoParams)]
pub struct GetPodcastDetailsQuery {
    pub user_id: i32,
    pub podcast_id: i32,
}

// Get episodes for a user - matches Python return_episodes endpoint
#[utoipa::path(
    get,
    path = "/return_episodes/{user_id}",
    tag = "podcasts",
    summary = "Return episodes",
    params(FeedQueryParams, ("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = EpisodesResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn return_episodes(
    Path(user_id): Path<i32>,
    Query(params): Query<FeedQueryParams>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<EpisodesResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;

    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    if !check_user_access(&state, &api_key, user_id).await? {
        return Err(AppError::forbidden("You can only return episodes of your own!"));
    }

    let limit  = params.limit.unwrap_or(50).min(200);
    let offset = params.offset.unwrap_or(0).max(0);
    // Parse since; default to epoch so the SQL clause is always present without dynamic strings
    let since = params.since.as_deref()
        .and_then(|s| chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").ok())
        .unwrap_or(chrono::DateTime::UNIX_EPOCH.naive_utc());

    let (episodes, total) = state.db_pool.return_episodes(user_id, limit, offset, since).await?;

    Ok(Json(EpisodesResponse { episodes, total }))
}

// Add a new podcast - matches Python add_podcast endpoint
#[utoipa::path(
    post,
    path = "/add_podcast",
    tag = "podcasts",
    summary = "Add podcast",
    request_body = AddPodcastRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = PodcastStatusResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn add_podcast(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<AddPodcastRequest>,
) -> Result<Json<PodcastStatusResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization - users can only add podcasts for themselves (or web key / admin)
    if !check_user_access(&state, &api_key, request.podcast_values.user_id).await? {
        return Err(AppError::forbidden("You can only add podcasts for yourself!"));
    }

    // Re-parse feed URL using backend feed-rs parsing instead of trusting frontend data
    let feed_url = &request.podcast_values.pod_feed_url;
    let user_id = request.podcast_values.user_id;
    
    // Get properly parsed podcast values from feed-rs
    // The body is handed to the episode import below so the feed is only downloaded once.
    let (parsed_podcast_values, feed_body) = state.db_pool.get_podcast_values_with_body(feed_url, user_id, None, None).await?;
    
    // Convert to PodcastValues struct using backend-parsed data
    let backend_podcast_values = PodcastValues {
        user_id,
        pod_title: parsed_podcast_values.get("podcastname").unwrap_or(&request.podcast_values.pod_title).clone(),
        pod_artwork: parsed_podcast_values.get("artworkurl").unwrap_or(&"".to_string()).clone(),
        pod_author: parsed_podcast_values.get("author").unwrap_or(&"".to_string()).clone(),
        categories: serde_json::from_str(parsed_podcast_values.get("categories").unwrap_or(&"{}".to_string())).unwrap_or_default(),
        pod_description: parsed_podcast_values.get("description").unwrap_or(&request.podcast_values.pod_description).clone(),
        pod_episode_count: parsed_podcast_values.get("episodecount").unwrap_or(&"0".to_string()).parse().unwrap_or(0),
        pod_feed_url: feed_url.clone(),
        pod_website: parsed_podcast_values.get("websiteurl").unwrap_or(&request.podcast_values.pod_website).clone(),
        pod_explicit: parsed_podcast_values.get("explicit").unwrap_or(&"False".to_string()) == "True",
    };
    
    // Add podcast to database immediately (without episodes)
    let podcast_id = state.db_pool.add_podcast_without_episodes(
        &backend_podcast_values,
        request.podcast_index_id.unwrap_or(0),
        None, // username
        None, // password
        crate::services::sync::SyncOrigin::Pinepods,
    ).await?;
    
    // Spawn background task to add episodes
    let _task_id = state.task_spawner.spawn_add_podcast_episodes_task(
        podcast_id,
        backend_podcast_values.pod_feed_url.clone(),
        backend_podcast_values.pod_artwork.clone(),
        backend_podcast_values.user_id,
        None, // username
        None, // password
        Some(feed_body),
    ).await?;
    
    Ok(Json(PodcastStatusResponse {
        success: true,
        podcast_id,
        first_episode_id: 0, // Episodes will be added in background
    }))
}

// Remove a podcast - matches Python remove_podcast endpoint
#[utoipa::path(
    post,
    path = "/remove_podcast",
    tag = "podcasts",
    summary = "Remove podcast",
    request_body = RemovePodcastRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = RemovePodcastResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn remove_podcast(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<RemovePodcastRequest>,
) -> Result<Json<RemovePodcastResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization - users can only remove their own podcasts (or web key / admin)
    if !check_user_access(&state, &api_key, request.user_id).await? {
        return Err(AppError::forbidden("You can only remove your own podcasts!"));
    }

    // Remove podcast from database
    state.db_pool.remove_podcast(
        &request.podcast_name,
        &request.podcast_url,
        request.user_id,
        crate::services::sync::SyncOrigin::Pinepods,
    ).await?;
    
    Ok(Json(RemovePodcastResponse { success: true }))
}

// Remove podcast by ID - matches Python remove_podcast_id endpoint
#[utoipa::path(
    post,
    path = "/remove_podcast_id",
    tag = "podcasts",
    summary = "Remove podcast id",
    request_body = RemovePodcastIdRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = RemovePodcastResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn remove_podcast_id(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<RemovePodcastIdRequest>,
) -> Result<Json<RemovePodcastResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization - users can only remove their own podcasts or have elevated access
    let requesting_user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    
    if requesting_user_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only remove your own podcasts!"));
    }
    // remove_podcast_id deletes by podcast id alone, so prove the podcast is the caller's.
    if !state.db_pool.verify_podcast_belongs_to_user(request.podcast_id, request.user_id).await? {
        return Err(AppError::forbidden("You can only remove your own podcasts!"));
    }

    // Remove podcast from database
    state.db_pool.remove_podcast_id(request.podcast_id, request.user_id, crate::services::sync::SyncOrigin::Pinepods).await?;
    
    Ok(Json(RemovePodcastResponse { success: true }))
}

// Get podcasts for a user - matches call_get_podcasts from frontend
#[utoipa::path(
    get,
    path = "/return_pods/{user_id}",
    tag = "podcasts",
    summary = "Return pods",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::PodcastListResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn return_pods(
    Path(user_id): Path<i32>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<crate::models::PodcastListResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization - users can only get their own episodes or have web key access (user ID 1)
    if !check_user_access(&state, &api_key, user_id).await? {
        return Err(AppError::forbidden("You can only return podcasts of your own!"));
    }

    // Get podcasts from database
    let pods = state.db_pool.return_pods(user_id).await?;
    
    Ok(Json(crate::models::PodcastListResponse { pods }))
}

// Get podcasts with extra stats for a user - matches call_get_podcasts_extra from frontend
#[utoipa::path(
    get,
    path = "/return_pods_extra/{user_id}",
    tag = "podcasts",
    summary = "Return pods extra",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::PodcastExtraListResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn return_pods_extra(
    Path(user_id): Path<i32>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<crate::models::PodcastExtraListResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization - users can only get their own episodes or have web key access (user ID 1)
    if !check_user_access(&state, &api_key, user_id).await? {
        return Err(AppError::forbidden("You can only return podcasts of your own!"));
    }

    // Get podcasts with extra stats from database
    let pods = state.db_pool.return_pods_extra(user_id).await?;
    
    Ok(Json(crate::models::PodcastExtraListResponse { pods }))
}

// Query parameters for check operations
#[derive(Deserialize, utoipa::IntoParams)]
pub struct CheckPodcastQuery {
    pub user_id: i32,
    pub podcast_name: String,
    pub podcast_url: String,
}

#[derive(Deserialize, utoipa::IntoParams)]
pub struct CheckEpisodeQuery {
    pub episode_title: String,
    pub episode_url: String,
}

#[derive(Deserialize, utoipa::IntoParams)]
pub struct TimeInfoQuery {
    pub user_id: i32,
}

// Get time info for a user - matches call_get_time_info from frontend
#[utoipa::path(
    get,
    path = "/get_time_info",
    tag = "podcasts",
    summary = "Get time info",
    params(TimeInfoQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::TimeInfoResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_time_info(
    Query(query): Query<TimeInfoQuery>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<crate::models::TimeInfoResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization - users can only get their own episodes or have web key access (user ID 1)
    if !check_user_access(&state, &api_key, query.user_id).await? {
        return Err(AppError::forbidden("You can only get your own time info!"));
    }

    // Get time info from database
    let time_info = state.db_pool.get_time_info(query.user_id).await?;
    
    Ok(Json(time_info))
}

// Check if podcast exists - matches call_check_podcast from frontend
#[utoipa::path(
    get,
    path = "/check_podcast",
    tag = "podcasts",
    summary = "Check podcast",
    params(CheckPodcastQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::CheckPodcastResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn check_podcast(
    Query(query): Query<CheckPodcastQuery>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<crate::models::CheckPodcastResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization - users can only get their own episodes or have web key access (user ID 1)
    if !check_user_access(&state, &api_key, query.user_id).await? {
        return Err(AppError::forbidden("You can only check your own podcasts!"));
    }

    // Check if podcast exists in database
    let exists = state.db_pool.check_podcast(query.user_id, &query.podcast_name, &query.podcast_url).await?;
    
    Ok(Json(crate::models::CheckPodcastResponse { exists }))
}

// Check if episode exists in database - matches call_check_episode_in_db from frontend
#[utoipa::path(
    get,
    path = "/check_episode_in_db/{user_id}",
    tag = "podcasts",
    summary = "Check episode in db",
    params(CheckEpisodeQuery, ("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::EpisodeInDbResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn check_episode_in_db(
    Path(user_id): Path<i32>,
    Query(query): Query<CheckEpisodeQuery>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<crate::models::EpisodeInDbResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization - users can only get their own episodes or have web key access (user ID 1)
    if !check_user_access(&state, &api_key, user_id).await? {
        return Err(AppError::forbidden("You can only check episodes in your own podcasts!"));
    }

    // Check if episode exists in database
    let episode_in_db = state.db_pool.check_episode_exists(user_id, &query.episode_title, &query.episode_url).await?;
    
    Ok(Json(crate::models::EpisodeInDbResponse { episode_in_db }))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct ResolveFeedEpisodeRequest {
    pub user_id: i32,
    /// The podcast's feed address.
    pub feed_url: String,
    /// The episode's audio address, as the feed lists it.
    pub episode_url: String,
    pub episode_title: String,
    /// The podcast's Podcast Index ID, when known.
    pub podcast_index_id: Option<i64>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct ResolveFeedEpisodeResponse {
    pub episode_id: i32,
    pub podcast_id: i32,
    /// Whether the user subscribes to the podcast.
    pub subscribed: bool,
}

/// The server's ID for an episode of any feed, so it can be played with progress kept, queued,
/// saved, downloaded or transcribed without subscribing. A podcast the user doesn't subscribe to
/// gets a row that stays out of their library, sync and refreshes; subscribing later keeps it.
#[utoipa::path(
    post,
    path = "/resolve_feed_episode",
    tag = "podcasts",
    summary = "Resolve an episode of any feed",
    request_body = ResolveFeedEpisodeRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = ResolveFeedEpisodeResponse),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Not your user"),
        (status = 404, description = "The feed has no such episode"),
    ),
)]
pub async fn resolve_feed_episode(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<ResolveFeedEpisodeRequest>,
) -> Result<Json<ResolveFeedEpisodeResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    if !check_user_access(&state, &api_key, request.user_id).await? {
        return Err(AppError::forbidden("You can only resolve episodes for yourself!"));
    }
    let user_id = request.user_id;
    let feed_url = request.feed_url.trim();
    if feed_url.is_empty() || (request.episode_url.is_empty() && request.episode_title.is_empty()) {
        return Err(AppError::bad_request("feed_url and the episode's url or title are required"));
    }
    if feed_url.starts_with("local://") {
        return Err(AppError::not_found("Episode not found"));
    }

    let db = &state.db_pool;
    let existing = db.podcast_row_for_feed(user_id, feed_url).await?;
    if feed_url == crate::services::episode_link::SINGLE_EPISODES_FEED {
        let podcast_id = existing.ok_or_else(|| AppError::not_found("Episode not found"))?;
        let episode_id = db.find_podcast_episode(podcast_id, &request.episode_url, &request.episode_title).await?;
        let episode_id = episode_id.ok_or_else(|| AppError::not_found("Episode not found"))?;
        return Ok(Json(ResolveFeedEpisodeResponse { episode_id, podcast_id, subscribed: false }));
    }
    let podcast_id = match existing {
        Some(id) => {
            db.mark_subscription_use(id, user_id, false, crate::services::sync::SyncOrigin::Pinepods).await?;
            id
        }
        None => {
            let (values, body) = db.get_podcast_values_with_body(feed_url, user_id, None, None).await?;
            let get = |k: &str| values.get(k).cloned().unwrap_or_default();
            let podcast_values = PodcastValues {
                user_id,
                pod_title: get("podcastname"),
                pod_artwork: get("artworkurl"),
                pod_author: get("author"),
                categories: serde_json::from_str(values.get("categories").map(String::as_str).unwrap_or("{}")).unwrap_or_default(),
                pod_description: get("description"),
                pod_episode_count: get("episodecount").parse().unwrap_or(0),
                pod_feed_url: feed_url.to_string(),
                pod_website: get("websiteurl"),
                pod_explicit: get("explicit") == "True",
            };
            db.add_unsubscribed_podcast(&podcast_values, request.podcast_index_id.unwrap_or(0), Some(&body)).await?
        }
    };

    let mut episode_id = db.find_podcast_episode(podcast_id, &request.episode_url, &request.episode_title).await?;
    if episode_id.is_none() && existing.is_some() {
        // The feed may have published it since the row was made: read the feed once more.
        let (values, body) = db.get_podcast_values_with_body(feed_url, user_id, None, None).await?;
        let artwork = values.get("artworkurl").cloned().unwrap_or_default();
        db.add_episodes(podcast_id, feed_url, &artwork, false, None, None, Some(&body)).await?;
        episode_id = db.find_podcast_episode(podcast_id, &request.episode_url, &request.episode_title).await?;
    }
    let episode_id = episode_id.ok_or_else(|| AppError::not_found("Episode not found"))?;
    let subscribed = db.podcast_subscribed(podcast_id).await?;
    Ok(Json(ResolveFeedEpisodeResponse { episode_id, podcast_id, subscribed }))
}

/// Where an added episode lands. Bottom is last. Top is under the episode playing: the
/// client's own hint when it sent one, else what any of the user's devices is playing,
/// else the very top. `position` falls back to the user's setting.
pub(crate) async fn resolve_queue_placement(
    state: &AppState,
    user_id: i32,
    position: Option<crate::models::QueueAddPosition>,
    playing: Option<(i32, bool)>,
) -> Result<crate::database::QueuePlacement, AppError> {
    use crate::database::QueuePlacement;
    let position = match position {
        Some(p) => p,
        None => state.db_pool.get_queue_add_position(user_id).await?,
    };
    if position == crate::models::QueueAddPosition::Bottom {
        return Ok(QueuePlacement::Bottom);
    }
    let anchor = match playing {
        Some(p) => Some(p),
        None => state.redis_client.active_session_anchor(user_id).await.ok().flatten(),
    };
    Ok(match anchor {
        Some((playing_episode_id, playing_is_youtube)) => QueuePlacement::Under { playing_episode_id, playing_is_youtube },
        None => QueuePlacement::Top,
    })
}

// Queue episode - matches call_queue_episode from frontend
#[utoipa::path(
    post,
    path = "/queue_pod",
    tag = "podcasts",
    summary = "Queue episode",
    request_body = crate::models::QueuePodcastRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::QueueResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn queue_episode(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<crate::models::QueuePodcastRequest>,
) -> Result<Json<crate::models::QueueResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization - users can only get their own episodes or have web key access (user ID 1)
    if !check_user_access(&state, &api_key, request.user_id).await? {
        return Err(AppError::forbidden("You can only queue episodes for yourself!"));
    }
    require_episode_owner(&state, request.user_id, request.episode_id, request.is_youtube).await?;

    let placement = resolve_queue_placement(
        &state,
        request.user_id,
        request.position,
        request.playing_episode_id.map(|id| (id, request.playing_is_youtube.unwrap_or(false))),
    ).await?;

    // Queue the episode
    let added = state.db_pool.queue_episode(request.episode_id, request.user_id, request.is_youtube, placement).await?;
    if added {
        let media = MediaRef::new(request.episode_id, request.is_youtube);
        crate::services::auto_processing::episodes_queued(&state.task_spawner, vec![media], request.user_id, Vec::new());
    }

    let message = if request.is_youtube {
        "Video queued successfully"
    } else {
        "Episode queued successfully"
    };

    Ok(Json(crate::models::QueueResponse {
        data: message.to_string(),
    }))
}

// Move a queued episode to the top of the queue (position 1), inserting it if it
// isn't queued yet. Called when a device starts playing so the currently-playing
// episode is always the queue anchor.
#[utoipa::path(
    post,
    path = "/queue_bump",
    tag = "podcasts",
    summary = "Move an episode to the top of the queue",
    request_body = crate::models::QueuePodcastRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::QueueResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn queue_episode_to_top(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<crate::models::QueuePodcastRequest>,
) -> Result<Json<crate::models::QueueResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;

    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    if !check_user_access(&state, &api_key, request.user_id).await? {
        return Err(AppError::forbidden("You can only queue episodes for yourself!"));
    }
    require_episode_owner(&state, request.user_id, request.episode_id, request.is_youtube).await?;

    let added = state.db_pool
        .move_queue_episode_to_top(request.episode_id, request.user_id, request.is_youtube)
        .await?;
    if added {
        let media = MediaRef::new(request.episode_id, request.is_youtube);
        crate::services::auto_processing::episodes_queued(&state.task_spawner, vec![media], request.user_id, Vec::new());
    }

    Ok(Json(crate::models::QueueResponse {
        data: "Episode moved to top of queue".to_string(),
    }))
}

// Remove queued episode - matches call_remove_queued_episode from frontend
#[utoipa::path(
    post,
    path = "/remove_queued_pod",
    tag = "podcasts",
    summary = "Remove queued episode",
    request_body = crate::models::QueuePodcastRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::QueueResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn remove_queued_episode(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<crate::models::QueuePodcastRequest>,
) -> Result<Json<crate::models::QueueResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization - users can only get their own episodes or have web key access (user ID 1)
    if !check_user_access(&state, &api_key, request.user_id).await? {
        return Err(AppError::forbidden("You can only remove your own queued episodes!"));
    }

    // Remove the episode from queue
    state.db_pool.remove_queued_episode(request.episode_id, request.user_id, request.is_youtube).await?;
    
    Ok(Json(crate::models::QueueResponse {
        data: "Successfully Removed Episode From Queue".to_string(),
    }))
}

#[utoipa::path(
    post,
    path = "/clear_queue",
    tag = "podcasts",
    summary = "Clear all queue",
    request_body = crate::models::ClearQueueRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::QueueResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn clear_all_queue(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<crate::models::ClearQueueRequest>,
) -> Result<Json<crate::models::QueueResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }
    if !check_user_access(&state, &api_key, request.user_id).await? {
        return Err(AppError::forbidden("You can only clear your own queue!"));
    }
    state.db_pool.clear_queue(request.user_id).await?;
    Ok(Json(crate::models::QueueResponse {
        data: "Queue cleared successfully".to_string(),
    }))
}

// Get queued episodes - matches call_get_queued_episodes from frontend
#[utoipa::path(
    get,
    path = "/get_queued_episodes",
    tag = "podcasts",
    summary = "Get queued episodes",
    params(TimeInfoQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::QueuedEpisodesResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_queued_episodes(
    Query(query): Query<TimeInfoQuery>, // Reuse TimeInfoQuery since it just needs user_id
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<crate::models::QueuedEpisodesResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization - users can only get their own queued episodes
    let _requesting_user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    
    // Check authorization - users can only get their own episodes or have web key access (user ID 1)
    if !check_user_access(&state, &api_key, query.user_id).await? {
        return Err(AppError::forbidden("You can only get your own queued episodes!"));
    }

    // Get queued episodes from database
    let data = state.db_pool.get_queued_episodes(query.user_id).await?;
    
    Ok(Json(crate::models::QueuedEpisodesResponse { data }))
}

// Reorder queue - matches call_reorder_queue from frontend
#[utoipa::path(
    post,
    path = "/reorder_queue",
    tag = "podcasts",
    summary = "Reorder queue",
    params(TimeInfoQuery),
    request_body = crate::models::ReorderQueueRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::ReorderQueueResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn reorder_queue(
    Query(query): Query<TimeInfoQuery>, // Reuse TimeInfoQuery since it just needs user_id
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<crate::models::ReorderQueueRequest>,
) -> Result<Json<crate::models::ReorderQueueResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization - users can only get their own episodes or have web key access (user ID 1)
    if !check_user_access(&state, &api_key, query.user_id).await? {
        return Err(AppError::forbidden("You can only reorder your own queue!"));
    }

    // Prefer the type-aware `episodes` list (carries is_youtube so podcast/YouTube
    // ids can't collide); fall back to the legacy id-only list for older clients.
    let items: Vec<(i32, Option<bool>)> = match (request.episodes, request.episode_ids) {
        (Some(episodes), _) => episodes
            .into_iter()
            .map(|e| (e.episode_id, Some(e.is_youtube)))
            .collect(),
        (None, Some(ids)) => ids.into_iter().map(|id| (id, None)).collect(),
        (None, None) => Vec::new(),
    };

    // Reorder the queue
    state.db_pool.reorder_queue(query.user_id, items).await?;

    Ok(Json(crate::models::ReorderQueueResponse {
        message: "Queue reordered successfully".to_string(),
    }))
}

/// Shuffle, sort or group the queue. The playing episode keeps its place.
#[utoipa::path(
    post,
    path = "/sort_queue",
    tag = "podcasts",
    summary = "Shuffle or sort the queue",
    request_body = crate::models::SortQueueRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The queue in its new order", body = crate::models::QueuedEpisodesResponse),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Another user's queue"),
    ),
)]
pub async fn sort_queue(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<crate::models::SortQueueRequest>,
) -> Result<Json<crate::models::QueuedEpisodesResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::unauthorized("Invalid API key"));
    }
    if !check_user_access(&state, &api_key, request.user_id).await? {
        return Err(AppError::forbidden("You can only sort your own queue!"));
    }

    let playing = match request.playing_episode_id {
        Some(id) => Some((id, request.playing_is_youtube.unwrap_or(false))),
        None => state.redis_client.active_session_anchor(request.user_id).await.ok().flatten(),
    };
    let queue = state.db_pool.get_queued_episodes(request.user_id).await?;
    let priorities = match request.order {
        crate::models::QueueOrder::Priority => state.db_pool.podcast_priorities(request.user_id).await?,
        _ => Default::default(),
    };
    let mut data =
        crate::services::queue_order::arrange(queue, request.order, request.group_by_podcast, playing, &priorities);
    if !request.preview {
        let items = data.iter().map(|e| (e.episodeid, Some(e.is_youtube))).collect();
        state.db_pool.reorder_queue(request.user_id, items).await?;
    }
    for (index, episode) in data.iter_mut().enumerate() {
        episode.queueposition = Some(index as i32 + 1);
    }
    Ok(Json(crate::models::QueuedEpisodesResponse { data }))
}

// Save episode - matches call_save_episode from frontend
#[utoipa::path(
    post,
    path = "/save_episode",
    tag = "podcasts",
    summary = "Save episode",
    request_body = crate::models::SavePodcastRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::SaveEpisodeResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn save_episode(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<crate::models::SavePodcastRequest>,
) -> Result<Json<crate::models::SaveEpisodeResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization - users can only get their own episodes or have web key access (user ID 1)
    if !check_user_access(&state, &api_key, request.user_id).await? {
        return Err(AppError::forbidden("You can only save episodes for yourself!"));
    }
    require_episode_owner(&state, request.user_id, request.episode_id, request.is_youtube).await?;

    // Save the episode
    state.db_pool.save_episode(request.episode_id, request.user_id, request.is_youtube).await?;
    
    let message = if request.is_youtube {
        "Video saved!"
    } else {
        "Episode saved!"
    };
    
    Ok(Json(crate::models::SaveEpisodeResponse {
        detail: message.to_string(),
    }))
}

// Remove saved episode - matches call_remove_saved_episode from frontend
#[utoipa::path(
    post,
    path = "/remove_saved_episode",
    tag = "podcasts",
    summary = "Remove saved episode",
    request_body = crate::models::SavePodcastRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::SaveEpisodeResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn remove_saved_episode(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<crate::models::SavePodcastRequest>,
) -> Result<Json<crate::models::SaveEpisodeResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization - users can only get their own episodes or have web key access (user ID 1)
    if !check_user_access(&state, &api_key, request.user_id).await? {
        return Err(AppError::forbidden("You can only remove your own saved episodes!"));
    }

    // Remove the saved episode
    state.db_pool.remove_saved_episode(request.episode_id, request.user_id, request.is_youtube).await?;
    
    let message = if request.is_youtube {
        "Saved video removed."
    } else {
        "Saved episode removed."
    };
    
    Ok(Json(crate::models::SaveEpisodeResponse {
        detail: message.to_string(),
    }))
}

// Get saved episodes - matches call_get_saved_episodes from frontend
#[utoipa::path(
    get,
    path = "/saved_episode_list/{user_id}",
    tag = "podcasts",
    summary = "Get saved episodes",
    params(ListQueryParams, ("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::SavedEpisodesResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_saved_episodes(
    Path(user_id): Path<i32>,
    Query(params): Query<ListQueryParams>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<crate::models::SavedEpisodesResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;

    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization - users can only get their own episodes or have web key access (user ID 1)
    if !check_user_access(&state, &api_key, user_id).await? {
        return Err(AppError::forbidden("You can only get your own saved episodes!"));
    }

    let limit = params.limit.unwrap_or(50).min(200).max(1);
    let offset = params.offset.unwrap_or(0).max(0);
    let sort_by = params.sort_by.as_deref().unwrap_or("date");
    let sort_order = params.sort_order.as_deref().unwrap_or("desc");
    let filter = params.filter.as_deref().unwrap_or("all");

    let (saved_episodes, total) = state.db_pool.get_saved_episodes(user_id, limit, offset, sort_by, sort_order, filter).await?;

    Ok(Json(crate::models::SavedEpisodesResponse { saved_episodes, total }))
}

// Add history - matches call_add_history from frontend
#[utoipa::path(
    post,
    path = "/record_podcast_history",
    tag = "podcasts",
    summary = "Add history",
    request_body = crate::models::HistoryAddRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::HistoryResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn add_history(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<crate::models::HistoryAddRequest>,
) -> Result<Json<crate::models::HistoryResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization - users can only get their own episodes or have web key access (user ID 1)
    if !check_user_access(&state, &api_key, request.user_id).await? {
        return Err(AppError::forbidden("You can only add history for yourself!"));
    }
    super::progress::record_play_start(&state, request.user_id, request.episode_id, request.is_youtube, request.episode_pos as f64).await?;

    Ok(Json(crate::models::HistoryResponse {
        detail: "History recorded successfully.".to_string(),
    }))
}

// Query parameters for get_podcast_id
#[derive(Deserialize, utoipa::IntoParams)]
pub struct GetPodcastIdQuery {
    pub user_id: i32,
    pub podcast_feed: String,
    pub podcast_title: String,
}

// Get podcast ID - matches Python get_podcast_id endpoint
#[utoipa::path(
    get,
    path = "/get_podcast_id",
    tag = "podcasts",
    summary = "Get podcast id",
    params(GetPodcastIdQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_podcast_id(
    Query(query): Query<GetPodcastIdQuery>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization - users can only get their own episodes or have web key access (user ID 1)
    if !check_user_access(&state, &api_key, query.user_id).await? {
        return Err(AppError::forbidden("You can only return pocast ids of your own podcasts!"));
    }

    // Get podcast ID from database
    let podcast_id = state.db_pool.get_podcast_id(query.user_id, &query.podcast_feed, &query.podcast_title).await?;
    
    // Return podcast ID in properly named field
    Ok(Json(serde_json::json!({ "podcast_id": podcast_id })))
}

// Query parameters for download_episode_list
#[derive(Deserialize, utoipa::IntoParams)]
pub struct DownloadEpisodeListQuery {
    pub user_id: i32,
}

// Get downloaded episodes list - matches Python download_episode_list endpoint
#[utoipa::path(
    get,
    path = "/download_episode_list",
    tag = "podcasts",
    summary = "Download episode list",
    params(DownloadEpisodeListQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = DownloadedEpisodesResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn download_episode_list(
    Query(query): Query<DownloadEpisodeListQuery>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<DownloadedEpisodesResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization - users can only get their own episodes or have web key access (user ID 1)
    if !check_user_access(&state, &api_key, query.user_id).await? {
        return Err(AppError::forbidden("You can only return downloaded episodes for yourself!"));
    }

    // Get downloaded episodes from database
    let downloaded_episodes = state.db_pool.download_episode_list(query.user_id).await?;
    
    Ok(Json(DownloadedEpisodesResponse { downloaded_episodes }))
}

// Get podcast-level download summary (no episodes, just counts per podcast)
#[utoipa::path(
    get,
    path = "/podcast_download_summary/{user_id}",
    tag = "podcasts",
    summary = "Get podcast download summary",
    params(ListQueryParams, ("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = PodcastDownloadSummaryResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_podcast_download_summary(
    Path(user_id): Path<i32>,
    Query(params): Query<ListQueryParams>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<PodcastDownloadSummaryResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }
    if !check_user_access(&state, &api_key, user_id).await? {
        return Err(AppError::forbidden("You can only get download summaries for yourself!"));
    }
    let search = params.search.as_deref().unwrap_or("");
    let filter = params.filter.as_deref().unwrap_or("all");
    let podcasts = state.db_pool.get_podcast_download_summary(user_id, search, filter).await?;
    Ok(Json(PodcastDownloadSummaryResponse { podcasts }))
}

// Get paginated downloaded episodes for one podcast, or every podcast when podcast_id is 0
#[utoipa::path(
    get,
    path = "/podcast_downloads_paged/{user_id}/{podcast_id}",
    tag = "podcasts",
    summary = "Get podcast downloads paged",
    description = "One page of the user's downloaded episodes and videos. Pass podcast_id 0 for every podcast. `search` is split on whitespace and every word must match the title or podcast name. `filter` is all, unplayed, in_progress or completed; `sort_by` is date, downloaded, duration or title.",
    params(ListQueryParams, ("user_id" = i32, Path), ("podcast_id" = i32, Path, description = "Podcast to list, or 0 for all")),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = DownloadedEpisodesPage),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_podcast_downloads_paged(
    Path((user_id, podcast_id)): Path<(i32, i32)>,
    Query(params): Query<ListQueryParams>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<DownloadedEpisodesPage>, AppError> {
    let api_key = extract_api_key(&headers)?;
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }
    if !check_user_access(&state, &api_key, user_id).await? {
        return Err(AppError::forbidden("You can only get your own downloads!"));
    }
    let limit = params.limit.unwrap_or(50).min(200).max(1);
    let offset = params.offset.unwrap_or(0).max(0);
    let search = params.search.as_deref().unwrap_or("");
    let filter = params.filter.as_deref().unwrap_or("all");
    let sort_by = params.sort_by.as_deref().unwrap_or("date");
    let sort_order = params.sort_order.as_deref().unwrap_or("desc");
    let (episodes, total) = state
        .db_pool
        .get_podcast_downloads_paged(user_id, podcast_id, limit, offset, search, filter, sort_by, sort_order)
        .await?;
    Ok(Json(DownloadedEpisodesPage { episodes, total }))
}

// Request models for download operations
#[derive(Deserialize, utoipa::ToSchema)]
pub struct DownloadPodcastRequest {
    pub episode_id: i32,
    pub user_id: i32,
    pub is_youtube: Option<bool>,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct DeleteEpisodeRequest {
    pub episode_id: i32,
    pub user_id: i32,
    pub is_youtube: Option<bool>,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct DownloadAllPodcastRequest {
    pub podcast_id: i32,
    pub user_id: i32,
    pub is_youtube: Option<bool>,
}

// Download a single episode - matches Python download_podcast endpoint
#[utoipa::path(
    post,
    path = "/download_podcast",
    tag = "podcasts",
    summary = "Download podcast",
    request_body = DownloadPodcastRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn download_podcast(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<DownloadPodcastRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization - users can only get their own episodes or have web key access (user ID 1)
    if !check_user_access(&state, &api_key, request.user_id).await? {
        return Err(AppError::forbidden("You can only download content for yourself!"));
    }
    require_episode_owner(&state, request.user_id, request.episode_id, request.is_youtube.unwrap_or(false)).await?;

    // Check if server downloads are enabled
    let downloads_enabled = state.downloads_enabled().await?;
    if !downloads_enabled {
        return Err(AppError::forbidden("Server downloads are disabled by the administrator."));
    }

    let is_youtube = request.is_youtube.unwrap_or(false);

    // Check if already downloaded
    let is_downloaded = state.db_pool.check_downloaded(request.user_id, request.episode_id, is_youtube).await?;
    if is_downloaded {
        if !is_youtube {
            state.db_pool.mark_download_manual(request.user_id, request.episode_id).await?;
        }
        return Ok(Json(serde_json::json!({ "detail": "Content already downloaded." })));
    }

    // Queue the download task using the task system
    let task_id = if is_youtube {
        state.task_spawner.spawn_download_youtube_video(request.episode_id, request.user_id).await?
    } else {
        state.task_spawner.spawn_download_podcast_episode(request.episode_id, request.user_id).await?
    };

    let content_type = if is_youtube { "YouTube video" } else { "Podcast episode" };
    
    Ok(Json(serde_json::json!({
        "detail": format!("{} download has been queued and will process in the background.", content_type),
        "task_id": task_id
    })))
}

// Delete a downloaded episode - matches Python delete_episode endpoint  
#[utoipa::path(
    post,
    path = "/delete_episode",
    tag = "podcasts",
    summary = "Delete episode",
    request_body = DeleteEpisodeRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn delete_episode(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<DeleteEpisodeRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization - users can only get their own episodes or have web key access (user ID 1)
    if !check_user_access(&state, &api_key, request.user_id).await? {
        return Err(AppError::forbidden("You can only delete your own downloads!"));
    }
    require_episode_owner(&state, request.user_id, request.episode_id, request.is_youtube.unwrap_or(false)).await?;

    let is_youtube = request.is_youtube.unwrap_or(false);
    delete_download(&state, request.user_id, request.episode_id, is_youtube).await?;

    let content_type = if is_youtube { "Video" } else { "Episode" };

    Ok(Json(serde_json::json!({
        "detail": format!("{} deleted successfully.", content_type)
    })))
}

// Remove a user's download of an episode (the row, then the file) or video (the row). Returns
// whether a download was removed. Local podcast files are managed on disk, so those are refused.
pub(crate) async fn delete_download(state: &AppState, user_id: i32, episode_id: i32, is_youtube: bool) -> Result<bool, AppError> {
    if !is_youtube {
        if let Ok(Some(feed_url)) = state.db_pool.get_feed_url_for_episode(episode_id).await {
            if feed_url.starts_with("local://") {
                return Err(AppError::bad_request(
                    "Cannot delete local podcast episodes. Manage audio files directly on the server and use Refresh to sync.",
                ));
            }
        }
    }

    // A video's audio is the shared copy every subscriber streams from, so only its row goes.
    if is_youtube {
        return Ok(state.db_pool.delete_episode(user_id, episode_id, true).await?);
    }
    state.db_pool.remove_episode_download(user_id, episode_id).await
}

// Download all episodes of a podcast - matches Python download_all_podcast endpoint
#[utoipa::path(
    post,
    path = "/download_all_podcast",
    tag = "podcasts",
    summary = "Download all podcast",
    request_body = DownloadAllPodcastRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn download_all_podcast(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<DownloadAllPodcastRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization - users can only get their own episodes or have web key access (user ID 1)
    if !check_user_access(&state, &api_key, request.user_id).await? {
        return Err(AppError::forbidden("You can only download content for yourself!"));
    }
    crate::handlers::require_podcast_owner(&state, request.user_id, request.podcast_id).await?;

    let is_youtube = request.is_youtube.unwrap_or(false);
    
    // Queue the download all task using the task system
    let task_id = if is_youtube {
        state.task_spawner.spawn_download_all_youtube_videos(request.podcast_id, request.user_id).await?
    } else {
        state.task_spawner.spawn_download_all_podcast_episodes(request.podcast_id, request.user_id).await?
    };

    let content_type = if is_youtube { "YouTube channel" } else { "Podcast" };
    
    Ok(Json(serde_json::json!({
        "detail": format!("All {} downloads have been queued and will process in the background.", content_type),
        "task_id": task_id
    })))
}

// Get download status for a user - matches Python download_status endpoint
#[utoipa::path(
    get,
    path = "/download_status/{user_id}",
    tag = "podcasts",
    operation_id = "podcast_download_status",
    summary = "Download status",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn download_status(
    Path(user_id): Path<i32>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization - users can only get their own episodes or have web key access (user ID 1)
    if !check_user_access(&state, &api_key, user_id).await? {
        return Err(AppError::forbidden("You can only get your own download status!"));
    }

    // Get download status from database
    let status = state.db_pool.get_download_status(user_id).await?;
    
    Ok(Json(serde_json::json!(status)))
}

// Query parameters for podcast_episodes
#[derive(Deserialize, utoipa::IntoParams)]
pub struct PodcastEpisodesQuery {
    pub user_id: i32,
    pub podcast_id: i32,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub sort_by: Option<String>,    // "date" | "duration" | "title" (downloads also: "downloaded")
    pub sort_order: Option<String>, // "asc" | "desc"
    /// Words (or "quoted phrases") that must each appear in the title or the description's text.
    /// Episodes with them in the title come first.
    pub search: Option<String>,
    /// `all` (default), `completed`, `incomplete`, `in_progress`, or `hidden` for only the episodes
    /// the user hid, which the others leave out.
    pub filter: Option<String>,
}

// Get episodes for a specific podcast - matches Python podcast_episodes endpoint
#[utoipa::path(
    get,
    path = "/podcast_episodes",
    tag = "podcasts",
    summary = "Podcast episodes",
    params(PodcastEpisodesQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = PodcastEpisodesResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn podcast_episodes(
    Query(query): Query<PodcastEpisodesQuery>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<PodcastEpisodesResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;

    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization - users can only get their own episodes or have web key access (user ID 1)
    if !check_user_access(&state, &api_key, query.user_id).await? {
        return Err(AppError::forbidden("You can only return episodes of your own!"));
    }

    let sort_by = query.sort_by.as_deref().unwrap_or("date");
    let sort_order = query.sort_order.as_deref().unwrap_or("desc");
    let filter = query.filter.as_deref().unwrap_or("all");
    let search = query.search.as_deref().unwrap_or("");

    // Get podcast episodes from database
    let (episodes, total) = state.db_pool
        .return_podcast_episodes_capitalized(
            query.user_id,
            query.podcast_id,
            query.limit,
            query.offset,
            sort_by,
            sort_order,
            search,
            filter,
        )
        .await?;

    let terms = crate::services::search_text::SearchTerms::parse(search);
    let episodes = if terms.is_empty() {
        episodes
    } else {
        episodes
            .into_iter()
            .map(|e| PodcastEpisode { match_rank: Some(terms.title_rank(&e.episodetitle)), ..e })
            .collect()
    };

    // Ad-detection summary per episode: what the episode page and list row show.
    let episode_ids: Vec<i32> = episodes.iter().filter(|e| !e.is_youtube).map(|e| e.episodeid).collect();
    let mut summaries = crate::services::ad_detection::ad_summaries_or_none(&state.db_pool, query.user_id, &episode_ids).await;
    let episodes: Vec<PodcastEpisode> = episodes
        .into_iter()
        .map(|mut e| {
            if let Some(s) = summaries.remove(&e.episodeid) {
                e.ads_detected = s.detected;
                e.ads_found = s.found;
                e.ad_count = s.count;
                e.ad_seconds = s.seconds;
                e.ads_pending = s.pending;
                e.audio_duration = s.audio_duration;
            }
            e
        })
        .collect();

    Ok(Json(PodcastEpisodesResponse { episodes, total }))
}

// Query parameters for get_podcast_id_from_ep_name
#[derive(Deserialize, utoipa::IntoParams)]
pub struct GetPodcastIdFromEpNameQuery {
    pub episode_name: String,
    pub episode_url: String,
    pub user_id: i32,
}

// Get podcast ID from episode name and URL - matches Python get_podcast_id_from_ep_name endpoint
#[utoipa::path(
    get,
    path = "/get_podcast_id_from_ep_name",
    tag = "podcasts",
    summary = "Get podcast id from ep name",
    params(GetPodcastIdFromEpNameQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_podcast_id_from_ep_name(
    Query(query): Query<GetPodcastIdFromEpNameQuery>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization - users can only get their own episodes or have web key access (user ID 1)
    if !check_user_access(&state, &api_key, query.user_id).await? {
        return Err(AppError::forbidden("You can only return podcast ids of your own episodes!"));
    }

    // Get podcast ID from episode name and URL
    let podcast_id = state.db_pool.get_podcast_id_from_episode_name(&query.episode_name, &query.episode_url, query.user_id).await?;
    
    Ok(Json(serde_json::json!({ "podcast_id": podcast_id })))
}

// Query parameters for get_episode_id_ep_name
#[derive(Deserialize, utoipa::IntoParams)]
pub struct GetEpisodeIdFromEpNameQuery {
    pub episode_url: String,
    pub user_id: i32,
}

// Get episode ID from episode URL - matches frontend call_get_episode_id function
#[utoipa::path(
    get,
    path = "/get_episode_id_ep_name",
    tag = "podcasts",
    summary = "Get episode id ep name",
    params(GetEpisodeIdFromEpNameQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_episode_id_ep_name(
    Query(query): Query<GetEpisodeIdFromEpNameQuery>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization - users can only get their own episodes or have web key access (user ID 1)
    if !check_user_access(&state, &api_key, query.user_id).await? {
        return Err(AppError::forbidden("You can only return episode ids of your own episodes!"));
    }

    // Get episode ID from URL
    let episode_id = state.db_pool.get_episode_id_from_url(&query.episode_url, query.user_id).await?;
    
    match episode_id {
        Some(id) => Ok(Json(serde_json::json!(id))),
        None => Err(AppError::not_found("Episode not found"))
    }
}

// Request for get_episode_metadata - matches Python EpisodeMetadata model
#[derive(Deserialize, utoipa::ToSchema)]
pub struct EpisodeMetadataRequest {
    pub episode_id: i32,
    pub user_id: i32,
    pub person_episode: Option<bool>,
    pub is_youtube: Option<bool>,
}

// Get episode metadata - matches Python get_episode_metadata endpoint exactly
#[utoipa::path(
    post,
    path = "/get_episode_metadata",
    tag = "podcasts",
    summary = "Get episode metadata",
    request_body = EpisodeMetadataRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_episode_metadata(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<EpisodeMetadataRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Your API key is either invalid or does not have correct permission"));
    }

    // Check if it's web key or user's own key
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    if key_id == request.user_id || is_web_key {
        if !request.person_episode.unwrap_or(false) {
            require_episode_owner(&state, request.user_id, request.episode_id, request.is_youtube.unwrap_or(false)).await?;
        }
        let mut episode = state.db_pool.get_episode_metadata(
            request.episode_id,
            request.user_id,
            request.person_episode.unwrap_or(false),
            request.is_youtube.unwrap_or(false)
        ).await?;
        // Ad-detection summary for the episode page (episodes only; videos use other kinds of
        // segments).
        if !request.is_youtube.unwrap_or(false) {
            if let Some(episode_id) = episode.get("episodeid").and_then(|v| v.as_i64()) {
                let mut summaries = crate::services::ad_detection::ad_summaries_or_none(
                    &state.db_pool, request.user_id, &[episode_id as i32]
                ).await;
                if let Some(s) = summaries.remove(&(episode_id as i32)) {
                    episode["ads_detected"] = serde_json::json!(s.detected);
                    episode["ads_found"] = serde_json::json!(s.found);
                    episode["ad_count"] = serde_json::json!(s.count);
                    episode["ad_seconds"] = serde_json::json!(s.seconds);
                    episode["ads_pending"] = serde_json::json!(s.pending);
                    episode["audio_duration"] = serde_json::json!(s.audio_duration);
                }
            }
        }
        
        Ok(Json(serde_json::json!({"episode": episode})))
    } else {
        Err(AppError::forbidden("You can only get metadata for yourself!"))
    }
}

// Query parameters for fetch_podcasting_2_data
#[derive(Deserialize, utoipa::IntoParams)]
pub struct FetchPodcasting2DataQuery {
    pub episode_id: i32,
    pub user_id: i32,
}

// Fetch podcasting 2.0 data for episode - matches Python fetch_podcasting_2_data endpoint exactly
#[utoipa::path(
    get,
    path = "/fetch_podcasting_2_data",
    tag = "podcasts",
    summary = "Fetch podcasting 2 data",
    params(FetchPodcasting2DataQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn fetch_podcasting_2_data(
    Query(query): Query<FetchPodcasting2DataQuery>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key or insufficient permissions"));
    }

    // Get the episode_id and user_id from query parameters  
    let episode_id = query.episode_id;
    let user_id = query.user_id;
    crate::handlers::require_user_access(&state, &api_key, user_id).await?;
    require_episode_owner(&state, user_id, episode_id, false).await?;
    
    // Call the database method to fetch podcasting 2.0 data
    let data = crate::services::chapters::podcasting_2_data(&state, user_id, episode_id).await?;
    
    Ok(Json(data))
}

// Request for get_auto_download_status - matches Python AutoDownloadStatusRequest
#[derive(Deserialize, utoipa::ToSchema)]
pub struct AutoDownloadStatusRequest {
    pub podcast_id: i32,
    pub user_id: i32,
}

// Response for auto download status - matches Python AutoDownloadStatusResponse
#[derive(Serialize, utoipa::ToSchema)]
pub struct AutoDownloadStatusResponse {
    pub auto_download: bool,
}

// Get auto download status - matches Python get_auto_download_status endpoint exactly
#[utoipa::path(
    post,
    path = "/get_auto_download_status",
    tag = "podcasts",
    summary = "Get auto download status",
    request_body = AutoDownloadStatusRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = AutoDownloadStatusResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_auto_download_status(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<AutoDownloadStatusRequest>,
) -> Result<Json<AutoDownloadStatusResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Your API key is either invalid or does not have correct permission"));
    }

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if key_id != request.user_id {
        return Err(AppError::forbidden("You can only get the status for your own podcast."));
    }

    let status = state.db_pool.call_get_auto_download_status(request.podcast_id, request.user_id).await?;
    if status.is_none() {
        return Err(AppError::not_found("Podcast not found"));
    }

    Ok(Json(AutoDownloadStatusResponse {
        auto_download: status.unwrap()
    }))
}

// Request for get_auto_queue_status (#648)
#[derive(Deserialize, utoipa::ToSchema)]
pub struct AutoQueueStatusRequest {
    pub podcast_id: i32,
    pub user_id: i32,
}

// Response for auto-queue status (#648)
#[derive(Serialize, utoipa::ToSchema)]
pub struct AutoQueueStatusResponse {
    pub auto_queue: bool,
    /// Where new episodes go in the queue, from -2 (lowest) to 2 (highest). 0 is normal.
    pub priority: i32,
    /// Which new episodes are left out.
    pub filter: crate::services::auto_queue_filter::AutoQueueFilter,
}

// Get auto-queue status for a podcast (#648)
#[utoipa::path(
    post,
    path = "/get_auto_queue_status",
    tag = "podcasts",
    summary = "Get auto queue status",
    request_body = AutoQueueStatusRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = AutoQueueStatusResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_auto_queue_status(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<AutoQueueStatusRequest>,
) -> Result<Json<AutoQueueStatusResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;

    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Your API key is either invalid or does not have correct permission"));
    }

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if key_id != request.user_id {
        return Err(AppError::forbidden("You can only get the status for your own podcast."));
    }

    let status = state.db_pool.call_get_auto_queue_status(request.podcast_id, request.user_id).await?;
    if status.is_none() {
        return Err(AppError::not_found("Podcast not found"));
    }

    let priority = state.db_pool.get_podcast_priority(request.podcast_id, request.user_id).await?.unwrap_or(0);

    let filter = state.db_pool.auto_queue_filter(request.podcast_id, request.user_id).await?.unwrap_or_default();

    Ok(Json(AutoQueueStatusResponse {
        auto_queue: status.unwrap(),
        priority,
        filter,
    }))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct AutoPlayNextStatusRequest {
    pub podcast_id: i32,
    pub user_id: i32,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct AutoPlayNextStatusResponse {
    pub auto_play_next: bool,
}

// Get auto play next status for a podcast
#[utoipa::path(
    post,
    path = "/get_auto_play_next_status",
    tag = "podcasts",
    summary = "Get auto play next status",
    request_body = AutoPlayNextStatusRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = AutoPlayNextStatusResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_auto_play_next_status(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<AutoPlayNextStatusRequest>,
) -> Result<Json<AutoPlayNextStatusResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;

    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Your API key is either invalid or does not have correct permission"));
    }

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if key_id != request.user_id {
        return Err(AppError::forbidden("You can only get the status for your own podcast."));
    }

    let status = state.db_pool.get_auto_play_next_status(request.podcast_id, request.user_id).await?;
    if status.is_none() {
        return Err(AppError::not_found("Podcast not found"));
    }

    Ok(Json(AutoPlayNextStatusResponse {
        auto_play_next: status.unwrap()
    }))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct NextPodcastEpisodeRequest {
    pub episode_id: i32,
    pub user_id: i32,
}

// Get the next episode in a podcast after the given episode (chronological order)
#[utoipa::path(
    post,
    path = "/get_next_podcast_episode",
    tag = "podcasts",
    summary = "Get next podcast episode",
    request_body = NextPodcastEpisodeRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::QueuedEpisode),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_next_podcast_episode(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<NextPodcastEpisodeRequest>,
) -> Result<Json<Option<crate::models::QueuedEpisode>>, AppError> {
    let api_key = extract_api_key(&headers)?;

    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Your API key is either invalid or does not have correct permission"));
    }

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if key_id != request.user_id {
        return Err(AppError::forbidden("You can only access your own episodes."));
    }
    require_episode_owner(&state, request.user_id, request.episode_id, false).await?;

    let episode = state.db_pool.get_next_podcast_episode(request.episode_id, request.user_id).await?;
    Ok(Json(episode))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct NextPlaylistEpisodeRequest {
    pub episode_id: i32,
    pub playlist_id: i32,
    pub user_id: i32,
}

#[utoipa::path(
    post,
    path = "/get_next_playlist_episode",
    tag = "podcasts",
    summary = "Get next playlist episode",
    request_body = NextPlaylistEpisodeRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::QueuedEpisode),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_next_playlist_episode(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<NextPlaylistEpisodeRequest>,
) -> Result<Json<Option<crate::models::QueuedEpisode>>, AppError> {
    let api_key = extract_api_key(&headers)?;

    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Your API key is either invalid or does not have correct permission"));
    }

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if key_id != request.user_id {
        return Err(AppError::forbidden("You can only access your own episodes."));
    }

    let episode = state.db_pool.get_next_playlist_episode(request.episode_id, request.playlist_id, request.user_id).await?;
    Ok(Json(episode))
}

// Query parameters for get_feed_cutoff_days
#[derive(Deserialize, utoipa::IntoParams)]
pub struct FeedCutoffDaysQuery {
    pub podcast_id: i32,
    pub user_id: i32,
}

// Response for feed cutoff days - matches Python response format
#[derive(Serialize, utoipa::ToSchema)]
pub struct FeedCutoffDaysResponse {
    pub podcast_id: i32,
    pub user_id: i32,
    pub feed_cutoff_days: i32,
}

// Get feed cutoff days - matches Python get_feed_cutoff_days endpoint exactly
#[utoipa::path(
    get,
    path = "/get_feed_cutoff_days",
    tag = "podcasts",
    summary = "Get feed cutoff days",
    params(FeedCutoffDaysQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = FeedCutoffDaysResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_feed_cutoff_days(
    Query(query): Query<FeedCutoffDaysQuery>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<FeedCutoffDaysResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Your API key is either invalid or does not have correct permission"));
    }

    // Check if it's web key or user's own key
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    if key_id == query.user_id || is_web_key {
        let feed_cutoff_days = state.db_pool.get_feed_cutoff_days(query.podcast_id, query.user_id).await?;
        if let Some(cutoff_days) = feed_cutoff_days {
            Ok(Json(FeedCutoffDaysResponse {
                podcast_id: query.podcast_id,
                user_id: query.user_id,
                feed_cutoff_days: cutoff_days
            }))
        } else {
            Err(AppError::not_found("Podcast not found or does not belong to the user."))
        }
    } else {
        Err(AppError::forbidden("You can only access settings of your own podcasts!"))
    }
}

// Request for podcast notification status - matches Python PodcastNotificationStatusData
#[derive(Deserialize, utoipa::ToSchema)]
pub struct PodcastNotificationStatusRequest {
    pub user_id: i32,
    pub podcast_id: i32,
}

// Response for notification status
#[derive(Serialize, utoipa::ToSchema)]
pub struct NotificationStatusResponse {
    pub enabled: bool,
}

// Get podcast notification status - matches Python podcast/notification_status endpoint exactly
#[utoipa::path(
    post,
    path = "/podcast/notification_status",
    tag = "podcasts",
    summary = "Get notification status",
    request_body = PodcastNotificationStatusRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = NotificationStatusResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_notification_status(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<PodcastNotificationStatusRequest>,
) -> Result<Json<NotificationStatusResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    if key_id == request.user_id || is_web_key {
        let enabled = state.db_pool.get_podcast_notification_status(
            request.podcast_id,
            request.user_id
        ).await?;
        Ok(Json(NotificationStatusResponse { enabled }))
    } else {
        Err(AppError::forbidden("You can only check your own podcast settings"))
    }
}

// Request for podcast favorite status
#[derive(Deserialize, utoipa::ToSchema)]
pub struct PodcastFavoriteStatusRequest {
    pub user_id: i32,
    pub podcast_id: i32,
}

// Response for favorite status
#[derive(Serialize, utoipa::ToSchema)]
pub struct FavoriteStatusResponse {
    pub is_favorite: bool,
}

// Get podcast favorite status
#[utoipa::path(
    post,
    path = "/podcast/favorite_status",
    tag = "podcasts",
    summary = "Get podcast favorite status",
    request_body = PodcastFavoriteStatusRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = FavoriteStatusResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_podcast_favorite_status(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<PodcastFavoriteStatusRequest>,
) -> Result<Json<FavoriteStatusResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;

    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    if key_id == request.user_id || is_web_key {
        let is_favorite = state.db_pool.get_podcast_favorite_status(request.user_id, request.podcast_id).await?;
        Ok(Json(FavoriteStatusResponse { is_favorite }))
    } else {
        Err(AppError::forbidden("You can only check your own podcast settings"))
    }
}

// Request for get_play_episode_details - matches Python PlayEpisodeDetailsRequest
#[derive(Deserialize, utoipa::ToSchema)]
pub struct PlayEpisodeDetailsRequest {
    pub podcast_id: i32,
    pub user_id: i32,
    pub is_youtube: Option<bool>,
}

// Response for play episode details - matches Python PlayEpisodeDetailsResponse
#[derive(Serialize, utoipa::ToSchema)]
pub struct PlayEpisodeDetailsResponse {
    pub playback_speed: f64,
    pub start_skip: i32,
    pub end_skip: i32,
    pub playback_speed_customized: bool,
    /// Play this podcast's video episodes without their picture.
    pub audio_only: bool,
}

// Get play episode details - matches Python get_play_episode_details endpoint exactly
#[utoipa::path(
    post,
    path = "/get_play_episode_details",
    tag = "podcasts",
    summary = "Get play episode details",
    request_body = PlayEpisodeDetailsRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = PlayEpisodeDetailsResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_play_episode_details(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<PlayEpisodeDetailsRequest>,
) -> Result<Json<PlayEpisodeDetailsResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Your API key is either invalid or does not have correct permission"));
    }

    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    if key_id == request.user_id || is_web_key {
        // Get all details in one function call
        let (playback_speed, start_skip, end_skip, playback_speed_customized, audio_only) = state.db_pool.get_play_episode_details(
            request.user_id,
            request.podcast_id,
            request.is_youtube.unwrap_or(false)
        ).await?;

        Ok(Json(PlayEpisodeDetailsResponse {
            playback_speed,
            start_skip,
            end_skip,
            playback_speed_customized,
            audio_only,
        }))
    } else {
        Err(AppError::forbidden("You can only get metadata for yourself!"))
    }
}

// Query parameters for fetch_podcasting_2_pod_data
#[derive(Deserialize, utoipa::IntoParams)]
pub struct FetchPodcasting2PodDataQuery {
    pub podcast_id: i32,
    pub user_id: i32,
}

// Fetch podcasting 2.0 podcast data - matches Python fetch_podcasting_2_pod_data endpoint exactly
#[utoipa::path(
    get,
    path = "/fetch_podcasting_2_pod_data",
    tag = "podcasts",
    summary = "Fetch podcasting 2 pod data",
    params(FetchPodcasting2PodDataQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn fetch_podcasting_2_pod_data(
    Query(query): Query<FetchPodcasting2PodDataQuery>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key or insufficient permissions"));
    }

    crate::handlers::require_user_access(&state, &api_key, query.user_id).await?;
    let data = state.db_pool.fetch_podcasting_2_pod_data(query.podcast_id, query.user_id).await?;
    
    Ok(Json(data))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct UpdateEpisodeDurationRequest {
    pub episode_id: i32,
    pub new_duration: i32,
    pub is_youtube: bool,
}

#[utoipa::path(
    post,
    path = "/update_episode_duration",
    tag = "podcasts",
    summary = "Update episode duration",
    request_body = UpdateEpisodeDurationRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn update_episode_duration(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<UpdateEpisodeDurationRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;

    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized(
            "Your API key is either invalid or does not have correct permission",
        ));
    }
    let caller = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    require_episode_owner(&state, caller, request.episode_id, request.is_youtube).await?;

    state
        .db_pool
        .update_episode_duration(request.episode_id, request.new_duration, request.is_youtube)
        .await?;
    Ok(Json(
        serde_json::json!({"detail": format!("Episode duration updated to {}", request.new_duration)}),
    ))
}

// Request for mark_episode_completed - matches Python MarkEpisodeCompletedData
#[derive(Deserialize, utoipa::ToSchema)]
pub struct MarkEpisodeCompletedRequest {
    pub episode_id: i32,
    pub user_id: i32,
    pub is_youtube: Option<bool>,
}

// Mark episode as completed - matches Python mark_episode_completed endpoint exactly
#[utoipa::path(
    post,
    path = "/mark_episode_completed",
    tag = "podcasts",
    summary = "Mark episode completed",
    request_body = MarkEpisodeCompletedRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn mark_episode_completed(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<MarkEpisodeCompletedRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Your API key is either invalid or does not have correct permission"));
    }

    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    if key_id == request.user_id || is_web_key {
        require_episode_owner(&state, request.user_id, request.episode_id, request.is_youtube.unwrap_or(false)).await?;
        state.db_pool.mark_episode_completed(
            request.episode_id,
            request.user_id,
            request.is_youtube.unwrap_or(false),
            crate::services::sync::SyncOrigin::Pinepods,
        ).await?;
        
        Ok(Json(serde_json::json!({ "detail": "Episode marked as completed." })))
    } else {
        Err(AppError::forbidden("You can only mark episodes as completed for yourself."))
    }
}

// Increment played count - matches Python increment_played endpoint exactly
#[utoipa::path(
    put,
    path = "/increment_played/{user_id}",
    tag = "podcasts",
    summary = "Increment played",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn increment_played(
    Path(user_id): Path<i32>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Your API key is either invalid or does not have correct permission"));
    }

    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    if key_id == user_id || is_web_key {
        state.db_pool.increment_played(user_id).await?;
        
        Ok(Json(serde_json::json!({ "detail": "Played count incremented." })))
    } else {
        Err(AppError::forbidden("You can only increment your own play count."))
    }
}

// Query parameters for get_podcast_id_from_ep_id
#[derive(Deserialize, utoipa::IntoParams)]
pub struct GetPodcastIdFromEpIdQuery {
    pub episode_id: i32,
    pub user_id: i32,
    pub is_youtube: Option<bool>,
}

// Get podcast ID from episode ID - matches Python get_podcast_id_from_ep_id endpoint exactly
#[utoipa::path(
    get,
    path = "/get_podcast_id_from_ep_id",
    tag = "podcasts",
    summary = "Get podcast id from ep id",
    params(GetPodcastIdFromEpIdQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_podcast_id_from_ep_id(
    Query(query): Query<GetPodcastIdFromEpIdQuery>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Your API key is either invalid or does not have correct permission"));
    }

    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    if key_id == query.user_id || is_web_key {
        require_episode_owner(&state, query.user_id, query.episode_id, query.is_youtube.unwrap_or(false)).await?;
        let podcast_id = state.db_pool.get_podcast_id_from_episode(
            query.episode_id,
            query.user_id,
            query.is_youtube.unwrap_or(false)
        ).await?;
        
        if let Some(podcast_id) = podcast_id {
            Ok(Json(serde_json::json!({ "podcast_id": podcast_id })))
        } else {
            Err(AppError::not_found("Episode not found or does not belong to user"))
        }
    } else {
        Err(AppError::forbidden("You can only return podcast ids of your own podcasts!"))
    }
}

// Query parameters for get_stats
#[derive(Deserialize, utoipa::IntoParams)]
pub struct GetStatsQuery {
    pub user_id: i32,
}

// Get user stats - matches Python get_stats endpoint exactly
#[utoipa::path(
    get,
    path = "/get_stats",
    tag = "podcasts",
    summary = "Get stats",
    params(GetStatsQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_stats(
    Query(query): Query<GetStatsQuery>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Your API key is either invalid or does not have correct permission"));
    }

    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    if key_id == query.user_id || is_web_key {
        let stats = state.db_pool.get_stats(query.user_id).await?;
        
        if let Some(mut stats) = stats {
            if let Some(obj) = stats.as_object_mut() {
                obj.extend(crate::handlers::sync_settings::user_stats_sync_fields(&state, &headers, query.user_id).await?);
            }
            Ok(Json(stats))
        } else {
            Err(AppError::not_found("Stats not found for the given user ID"))
        }
    } else {
        Err(AppError::forbidden("You can only get stats for your own account."))
    }
}

// Query parameters for get_extended_stats
#[derive(Deserialize, utoipa::IntoParams)]
pub struct GetExtendedStatsQuery {
    pub user_id: i32,
}

// Get extended user stats with rich listening insights
#[utoipa::path(
    get,
    path = "/get_extended_stats",
    tag = "podcasts",
    summary = "Get extended stats",
    params(GetExtendedStatsQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_extended_stats(
    Query(query): Query<GetExtendedStatsQuery>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;

    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Your API key is either invalid or does not have correct permission"));
    }

    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    if key_id == query.user_id || is_web_key {
        let stats = state.db_pool.get_extended_stats(query.user_id).await?;
        Ok(Json(stats))
    } else {
        Err(AppError::forbidden("You can only get stats for your own account."))
    }
}

#[derive(Deserialize, utoipa::IntoParams)]
pub struct ListeningReportQuery {
    pub user_id: i32,
    /// First day of the period (`YYYY-MM-DD`, the user's timezone). With `end`; both omitted
    /// for all time.
    pub start: Option<String>,
    /// Last day of the period, inclusive.
    pub end: Option<String>,
}

/// What the user listened to over a period or all time: totals, top podcasts, episodes,
/// categories and people, when they listened, sessions, time saved, apps and downloads.
#[utoipa::path(
    get,
    path = "/listening_report",
    tag = "podcasts",
    summary = "Get a listening report",
    params(ListeningReportQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The report", body = crate::database::ListeningReport),
        (status = 400, description = "A malformed or one-sided period"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Another user's report"),
    ),
)]
pub async fn get_listening_report(
    Query(query): Query<ListeningReportQuery>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<crate::database::ListeningReport>, AppError> {
    let api_key = extract_api_key(&headers)?;
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::unauthorized("Your API key is either invalid or does not have correct permission"));
    }
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if key_id != query.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only get stats for your own account."));
    }
    let day = |s: &str| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| AppError::bad_request("Dates are YYYY-MM-DD"));
    let range = match (query.start.as_deref(), query.end.as_deref()) {
        (None, None) => None,
        (Some(s), Some(e)) => {
            let (s, e) = (day(s)?, day(e)?);
            if e < s {
                return Err(AppError::bad_request("The period ends before it starts"));
            }
            Some((s, e))
        }
        _ => return Err(AppError::bad_request("Give both start and end, or neither")),
    };
    Ok(Json(state.db_pool.listening_report(query.user_id, range).await?))
}

#[derive(Deserialize, utoipa::IntoParams)]
pub struct RewindQuery {
    pub user_id: i32,
    /// `YYYY` for a year, `YYYY-MM` for a month (the user's timezone).
    pub period: String,
}

/// A month's or a year's listening for the Rewind story: the period's listening report, the
/// period before's total, the first play and the podcasts first played in it.
#[utoipa::path(
    get,
    path = "/rewind",
    tag = "podcasts",
    summary = "Get a Rewind",
    params(RewindQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The Rewind", body = crate::database::Rewind),
        (status = 400, description = "A malformed period"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Another user's Rewind"),
    ),
)]
pub async fn get_rewind(
    Query(query): Query<RewindQuery>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<crate::database::Rewind>, AppError> {
    let api_key = extract_api_key(&headers)?;
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::unauthorized("Your API key is either invalid or does not have correct permission"));
    }
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if key_id != query.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only get stats for your own account."));
    }
    match state.db_pool.rewind(query.user_id, &query.period).await? {
        Some(rewind) => Ok(Json(rewind)),
        None => Err(AppError::bad_request("The period is YYYY or YYYY-MM")),
    }
}

// Get PinePods version - matches Python get_pinepods_version endpoint exactly
#[utoipa::path(
    get,
    path = "/get_pinepods_version",
    tag = "podcasts",
    summary = "Get pinepods version",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_pinepods_version(
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Your API key is either invalid or does not have correct permission"));
    }

    let version = state.db_pool.get_pinepods_version().await?;
    
    Ok(Json(serde_json::json!({ "data": version })))
}

// Request for search_data - matches Python SearchPodcastData
#[derive(Deserialize, utoipa::ToSchema)]
pub struct SearchDataRequest {
    pub search_term: String,
    pub user_id: i32,
    #[serde(default)]
    pub categories: Option<Vec<String>>,
}

#[derive(Deserialize, Default, utoipa::IntoParams)]
pub struct SearchQueryParams {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub filter: Option<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct SearchDataResponse {
    pub data: Vec<serde_json::Value>,
    pub total: i64,
}

// Search data - matches Python search_data endpoint exactly
#[utoipa::path(
    post,
    path = "/search_data",
    tag = "podcasts",
    summary = "Search data",
    params(SearchQueryParams),
    request_body = SearchDataRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = SearchDataResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn search_data(
    Query(params): Query<SearchQueryParams>,
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<SearchDataRequest>,
) -> Result<Json<SearchDataResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;

    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Your API key is either invalid or does not have correct permission"));
    }
    crate::handlers::require_user_access(&state, &api_key, request.user_id).await?;

    let limit  = params.limit.unwrap_or(50).min(200);
    let offset = params.offset.unwrap_or(0).max(0);
    let filter = params.filter.as_deref().unwrap_or("all");

    let (result, total) = state.db_pool
        .search_data(
            &request.search_term,
            request.user_id,
            request.categories.as_deref().unwrap_or(&[]),
            limit,
            offset,
            filter,
        )
        .await?;

    Ok(Json(SearchDataResponse { data: result, total }))
}

// Request for fetch_transcript - proxy to avoid CORS issues
#[derive(Deserialize, utoipa::ToSchema)]
pub struct FetchTranscriptRequest {
    pub url: String,
}

// Fetch transcript - proxy endpoint to avoid CORS issues
#[utoipa::path(
    post,
    path = "/fetch_transcript",
    tag = "podcasts",
    summary = "Fetch transcript",
    request_body = FetchTranscriptRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn fetch_transcript(
    headers: HeaderMap,
    State(_state): State<AppState>,
    Json(request): Json<FetchTranscriptRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;

    // Verify API key
    let is_valid = _state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Your API key is either invalid or does not have correct permission"));
    }

    // Internal AI transcript (#726): resolve from the DB and return as SRT so it renders through
    // the same transcript UI as feed transcripts. URL form: pinepods-internal://transcript/<id>
    // (`youtube/<id>` for a video's, `upload/<id>` for the user's own.)
    if let Some(rest) = request.url.strip_prefix(crate::services::media::INTERNAL_TRANSCRIPT_PREFIX) {
        // A transcript the user uploaded: SRT, or plain text without times.
        if let Some(episode_id) = rest.strip_prefix("upload/").and_then(|id| id.parse::<i32>().ok()) {
            let user_id = _state.db_pool.get_user_id_from_api_key(&api_key).await?;
            require_episode_owner(&_state, user_id, episode_id, false).await?;
            return Ok(Json(match crate::services::uploaded_transcripts::content(&_state.db_pool, episode_id, user_id).await? {
                Some(content) => serde_json::json!({ "success": true, "content": content }),
                None => serde_json::json!({ "success": false, "error": "No transcript available" }),
            }));
        }
        if let Some(media) = MediaRef::from_transcript_url(&request.url) {
            let user_id = _state.db_pool.get_user_id_from_api_key(&api_key).await?;
            require_episode_owner(&_state, user_id, media.id(), media.is_video()).await?;
            return match crate::services::transcription::get_episode_transcript_srt(&_state.db_pool, media).await {
                Ok(Some(srt)) => Ok(Json(serde_json::json!({ "success": true, "content": srt }))),
                Ok(None) => Ok(Json(serde_json::json!({ "success": false, "error": "No transcript available" }))),
                Err(e) => Ok(Json(serde_json::json!({ "success": false, "error": e }))),
            };
        }
        return Ok(Json(serde_json::json!({ "success": false, "error": "Invalid internal transcript URL" })));
    }

    // The URL is caller-supplied and the body is returned, so keep it off internal hosts.
    if let Err(reason) = crate::services::url_guard::ensure_safe_public_url_async(&request.url).await {
        warn!("Refusing to fetch transcript from unsafe URL {}: {}", request.url, reason);
        return Err(AppError::bad_request("Transcript URL is not allowed"));
    }

    match crate::services::http::feed_client().get(&request.url).send().await {
        Ok(response) => {
            match response.text().await {
                Ok(content) => {
                    Ok(Json(serde_json::json!({
                        "success": true,
                        "content": content
                    })))
                }
                Err(e) => {
                    Ok(Json(serde_json::json!({
                        "success": false,
                        "error": format!("Failed to read response text: {}", e)
                    })))
                }
            }
        }
        Err(e) => {
            Ok(Json(serde_json::json!({
                "success": false,
                "error": format!("Failed to fetch transcript: {}", e)
            })))
        }
    }
}

// Query struct for home_overview
#[derive(Deserialize, utoipa::IntoParams)]
pub struct HomeOverviewQuery {
    pub user_id: i32,
}

// Get home overview - matches Python api_home_overview function
#[utoipa::path(
    get,
    path = "/home_overview",
    tag = "podcasts",
    summary = "Home overview",
    params(HomeOverviewQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn home_overview(
    State(state): State<crate::AppState>,
    headers: HeaderMap,
    Query(query): Query<HomeOverviewQuery>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - user can only access their own data
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    if key_id != query.user_id {
        return Err(AppError::forbidden("You can only view your own home overview!"));
    }

    let home_data = state.db_pool.get_home_overview(query.user_id).await?;
    
    Ok(Json(home_data))
}

// Query struct for get_playlists
#[derive(Deserialize, utoipa::IntoParams)]
pub struct GetPlaylistsQuery {
    pub user_id: i32,
}

// Get playlists - matches Python api_get_playlists function
#[utoipa::path(
    get,
    path = "/get_playlists",
    tag = "podcasts",
    summary = "Get playlists",
    params(GetPlaylistsQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_playlists(
    State(state): State<crate::AppState>,
    headers: HeaderMap,
    Query(query): Query<GetPlaylistsQuery>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - user can only access their own data
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    if key_id != query.user_id {
        return Err(AppError::forbidden("You can only view your own playlists!"));
    }

    let playlists = state.db_pool.get_playlists(query.user_id).await?;
    
    Ok(Json(serde_json::json!({ "playlists": playlists })))
}

// Request struct for mark_episode_uncompleted
#[derive(Deserialize, utoipa::ToSchema)]
pub struct MarkEpisodeUncompletedRequest {
    pub episode_id: i32,
    pub user_id: i32,
    #[serde(default)]
    pub is_youtube: bool,
}

// Mark episode as uncompleted - matches Python api_mark_episode_uncompleted function
#[utoipa::path(
    post,
    path = "/mark_episode_uncompleted",
    tag = "podcasts",
    summary = "Mark episode uncompleted",
    request_body = MarkEpisodeUncompletedRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn mark_episode_uncompleted(
    State(state): State<crate::AppState>,
    headers: HeaderMap,
    Json(request): Json<MarkEpisodeUncompletedRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - user can only mark their own episodes as uncompleted
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    if key_id != request.user_id {
        return Err(AppError::forbidden("You can only mark episodes as uncompleted for yourself."));
    }
    require_episode_owner(&state, request.user_id, request.episode_id, request.is_youtube).await?;

    state.db_pool.mark_episode_uncompleted(request.episode_id, request.user_id, request.is_youtube, crate::services::sync::SyncOrigin::Pinepods).await?;
    
    Ok(Json(serde_json::json!({ "detail": "Episode marked as uncompleted." })))
}

// Request struct for record_listen_duration
#[derive(Deserialize, utoipa::ToSchema)]
pub struct RecordListenDurationRequest {
    pub episode_id: i32,
    pub user_id: i32,
    pub listen_duration: f64,
    #[serde(default)]
    pub is_youtube: bool,
    /// The player's duration for the episode in seconds, if it knows it. Stored when the feed
    /// gave none (new episodes beyond the newest few are inserted with duration 0).
    #[serde(default)]
    pub episode_duration: Option<f64>,
}

// The position report of apps older than `POST /progress`.
#[utoipa::path(
    post,
    path = "/record_listen_duration",
    tag = "podcasts",
    summary = "Record listen duration",
    request_body = RecordListenDurationRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn record_listen_duration(
    State(state): State<crate::AppState>,
    headers: HeaderMap,
    Json(data): Json<RecordListenDurationRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Ignore listen duration for episodes with ID 0
    if data.episode_id == 0 {
        return Ok(Json(serde_json::json!({ "detail": "Listen duration for episode ID 0 is ignored." })));
    }

    // Check authorization - web key or user can only record their own duration
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != data.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only record your own listen duration"));
    }
    super::progress::record_untimed_position(
        &state,
        &api_key,
        data.user_id,
        data.episode_id,
        data.is_youtube,
        data.listen_duration,
        data.episode_duration,
    )
    .await?;

    Ok(Json(serde_json::json!({ "detail": "Listen duration recorded." })))
}

// Get user history - matches Python user_history endpoint exactly
#[utoipa::path(
    get,
    path = "/user_history/{user_id}",
    tag = "podcasts",
    summary = "User history",
    params(ListQueryParams, ("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn user_history(
    State(state): State<AppState>,
    Path(user_id): Path<i32>,
    Query(params): Query<ListQueryParams>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or user can only get their own history
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != user_id && !is_web_key {
        return Err(AppError::forbidden("You can only return history for yourself!"));
    }

    let limit = params.limit.unwrap_or(50).min(200).max(1);
    let offset = params.offset.unwrap_or(0).max(0);
    let sort_by = params.sort_by.as_deref().unwrap_or("date");
    let sort_order = params.sort_order.as_deref().unwrap_or("desc");
    let filter = params.filter.as_deref().unwrap_or("all");

    let (history, total) = state.db_pool.user_history(user_id, limit, offset, sort_by, sort_order, filter).await?;
    Ok(Json(serde_json::json!({ "data": history, "total": total })))
}

// Increment listen time - matches Python increment_listen_time endpoint exactly
#[utoipa::path(
    put,
    path = "/increment_listen_time/{user_id}",
    tag = "podcasts",
    summary = "Increment listen time",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn increment_listen_time(
    State(state): State<AppState>,
    Path(user_id): Path<i32>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or user can only increment their own time
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != user_id && !is_web_key {
        return Err(AppError::forbidden("You can only increment your own listen time."));
    }

    super::progress::record_untimed_minute(&state, &api_key, user_id).await?;
    Ok(Json(serde_json::json!({ "detail": "Listen time incremented." })))
}

// Request struct for get_playback_speed
#[derive(Deserialize, utoipa::ToSchema)]
pub struct GetPlaybackSpeedRequest {
    pub user_id: i32,
    pub podcast_id: Option<i32>,
}

// Get playback speed - matches Python get_playback_speed endpoint exactly
#[utoipa::path(
    post,
    path = "/get_playback_speed",
    tag = "podcasts",
    summary = "Get playback speed",
    request_body = GetPlaybackSpeedRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_playback_speed(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(data): Json<GetPlaybackSpeedRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or user can only get their own playback speed
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != data.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only get metadata for yourself!"));
    }

    let playback_speed = state.db_pool.get_playback_speed(data.user_id, false, data.podcast_id).await?;
    Ok(Json(serde_json::json!({ "playback_speed": playback_speed })))
}

// Request struct for get_auto_download_delete_days (#655)
#[derive(Deserialize, utoipa::ToSchema)]
pub struct GetAutoDownloadDeleteDaysRequest {
    pub user_id: i32,
    pub podcast_id: Option<i32>,
}

// Get auto-delete-downloads days (#655) - user default (no podcast_id) or per-podcast raw value
#[utoipa::path(
    post,
    path = "/get_auto_download_delete_days",
    tag = "podcasts",
    summary = "Get auto-delete downloads days",
    request_body = GetAutoDownloadDeleteDaysRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_auto_download_delete_days(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(data): Json<GetAutoDownloadDeleteDaysRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or user can only get their own metadata
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != data.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only get metadata for yourself!"));
    }

    let (days, customized) = state.db_pool.get_auto_download_delete_days(data.user_id, data.podcast_id).await?;
    Ok(Json(serde_json::json!({ "days": days, "customized": customized })))
}

// Request struct for get_default_volume (#828)
#[derive(Deserialize, utoipa::ToSchema)]
pub struct GetDefaultVolumeRequest {
    pub user_id: i32,
}

// Get per-user default playback volume (0-100) (#828)
#[utoipa::path(
    post,
    path = "/get_default_volume",
    tag = "podcasts",
    summary = "Get default volume",
    request_body = GetDefaultVolumeRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_default_volume(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(data): Json<GetDefaultVolumeRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or user can only get their own metadata
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != data.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only get metadata for yourself!"));
    }

    let volume = state.db_pool.get_default_volume(data.user_id).await?;
    Ok(Json(serde_json::json!({ "default_volume": volume })))
}

// Query struct for get_playlist_episodes
#[derive(Deserialize, utoipa::IntoParams)]
pub struct GetPlaylistEpisodesQuery {
    pub user_id: i32,
    pub playlist_id: i32,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

// Get playlist episodes - UPDATED to use dynamic playlist system
#[utoipa::path(
    get,
    path = "/get_playlist_episodes",
    tag = "podcasts",
    summary = "Get playlist episodes",
    params(GetPlaylistEpisodesQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_playlist_episodes(
    State(state): State<crate::AppState>,
    headers: HeaderMap,
    Query(query): Query<GetPlaylistEpisodesQuery>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - user can only access their own playlists
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    if key_id != query.user_id {
        return Err(AppError::forbidden("You can only view your own playlist episodes!"));
    }

    let limit = query.limit.unwrap_or(50).min(200).max(1);
    let offset = query.offset.unwrap_or(0).max(0);

    // Refresh PlaylistContents on first page load so next-episode lookups stay in sync
    // with what the user sees in the UI.
    if offset == 0 {
        if let Err(e) = state.db_pool.update_playlist_contents(query.playlist_id).await {
            tracing::warn!("Failed to refresh playlist contents for {}: {}", query.playlist_id, e);
        }
    }

    // Use new dynamic playlist system
    let playlist_response = state.db_pool.get_playlist_episodes_dynamic(
        query.playlist_id,
        query.user_id,
        limit,
        offset,
    ).await?;

    // Return in format expected by frontend
    Ok(Json(serde_json::to_value(playlist_response)?))
}

// Get podcast details - matches Python get_podcast_details endpoint
#[utoipa::path(
    get,
    path = "/get_podcast_details",
    tag = "podcasts",
    summary = "Get podcast details",
    params(GetPodcastDetailsQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_podcast_details(
    State(state): State<crate::AppState>,
    headers: HeaderMap,
    Query(query): Query<GetPodcastDetailsQuery>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    
    // Check authorization - user can only access their own podcasts
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    
    if key_id != query.user_id {
        return Err(AppError::forbidden("You can only view your own podcast details!"));
    }
    
    let podcast_details = state.db_pool.get_podcast_details(query.user_id, query.podcast_id).await?;
    
    Ok(Json(serde_json::json!({ "details": podcast_details })))
}

// Query struct for YouTube episodes endpoint
#[derive(Deserialize, utoipa::IntoParams)]
pub struct YouTubeEpisodesQuery {
    pub user_id: i32,
    pub podcast_id: i32,
}

// Get YouTube episodes - matches Python api_youtube_episodes function exactly
#[utoipa::path(
    get,
    path = "/youtube_episodes",
    tag = "podcasts",
    summary = "Youtube episodes",
    params(YouTubeEpisodesQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn youtube_episodes(
    State(state): State<crate::AppState>,
    headers: HeaderMap,
    Query(query): Query<YouTubeEpisodesQuery>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or user can only return episodes of their own
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != query.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only return episodes of your own!"));
    }

    let episodes = state.db_pool.return_youtube_episodes(query.user_id, query.podcast_id).await?;
    
    let episodes_result = episodes.unwrap_or_else(|| vec![]);
    
    Ok(Json(serde_json::json!({ "episodes": episodes_result })))
}

// Request struct for removing YouTube channel
#[derive(Deserialize, utoipa::ToSchema)]
pub struct RemoveYouTubeChannelRequest {
    pub user_id: i32,
    pub channel_name: String,
    pub channel_url: String,
}

// Remove YouTube channel - matches Python api_remove_youtube_channel_route function exactly
#[utoipa::path(
    post,
    path = "/remove_youtube_channel",
    tag = "podcasts",
    summary = "Remove youtube channel",
    request_body = RemoveYouTubeChannelRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn remove_youtube_channel(
    State(state): State<crate::AppState>,
    headers: HeaderMap,
    Json(data): Json<RemoveYouTubeChannelRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check if the provided API key is the web key (elevated access)
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    
    if !is_web_key {
        // Get user ID from API key and check authorization
        let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
        if data.user_id != user_id_from_api_key {
            return Err(AppError::forbidden("You are not authorized to remove channels for other users"));
        }
    }

    // Remove the YouTube channel
    state.db_pool.remove_youtube_channel_by_url(
        &data.channel_name,
        &data.channel_url,
        data.user_id,
    ).await?;

    Ok(Json(serde_json::json!({ "success": true })))
}

// Query struct for stream endpoint
#[derive(Deserialize, utoipa::IntoParams)]
pub struct StreamQuery {
    pub api_key: String,
    // `amp;user_id` / `amp;type` aliases tolerate RSS stream URLs pasted raw (un-decoded)
    // from feed XML, where the mandatory `&amp;` entity mangles later param names (issue #927).
    #[serde(alias = "amp;user_id")]
    pub user_id: i32,
    #[serde(rename = "type", alias = "amp;type")]
    pub source_type: Option<String>,
    /// For a downloaded video episode: send its sound as an audio file instead of the video. The first
    /// request for an episode waits while the server takes the sound out.
    pub audio_only: Option<bool>,
}

// Stream episode - matches Python stream_episode function exactly
#[utoipa::path(
    get,
    path = "/stream/{episode_id}",
    tag = "podcasts",
    summary = "Stream episode",
    description = "Sends the episode's file on the server. Without one, a podcast episode is fetched from its host and passed on.",
    params(StreamQuery, ("episode_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Audio/media stream", content_type = "application/octet-stream"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "No such episode, or its audio is neither on the server nor with its host"),
    ),
)]
pub async fn stream_episode(
    State(state): State<crate::AppState>,
    Path(episode_id): Path<i32>,
    Query(query): Query<StreamQuery>,
    headers: HeaderMap,
    method: axum::http::Method,
) -> Result<axum::response::Response, AppError> {
    tracing::debug!("Stream request for episode {} (user_id {})", episode_id, query.user_id);
    authorize_stream_key(&state, &query, episode_id).await?;

    // Choose which lookup to use based on source_type
    let is_youtube = query.source_type.as_deref() == Some("youtube");
    let mut file_path = if is_youtube {
        info!("Looking up YouTube video file path");
        state.db_pool.get_youtube_video_location(episode_id, query.user_id).await?
    } else {
        info!("Looking up regular episode file path");
        state.db_pool.get_download_location(episode_id, query.user_id).await?
    };
    let is_there = async |path: &str| tokio::fs::metadata(path).await.is_ok_and(|m| m.is_file());
    if let Some(path) = &file_path {
        if !is_there(path).await {
            // It may have been renamed since the lookup.
            let now = if is_youtube { None } else { state.db_pool.get_download_location(episode_id, query.user_id).await? };
            file_path = match now {
                Some(now) if now != *path && is_there(&now).await => Some(now),
                _ => {
                    warn!("Downloaded file {} is missing. Is the downloads folder mounted?", path);
                    None
                }
            };
        }
    }

    // Fall back to local-media episodes, which are not recorded in DownloadedEpisodes.
    // Their episode URL is a local:// pseudo-URL pointing under /opt/pinepods/local-media.
    if file_path.is_none() && !is_youtube {
        if let Some(url) = state.db_pool.get_episode_url_for_stream(episode_id, query.user_id).await? {
            if let Some(raw) = url.strip_prefix("local://") {
                // validate_local_media_path canonicalizes and blocks path traversal outside the root
                let resolved = crate::handlers::local_podcast::validate_local_media_path(raw)?;
                info!("Resolved local-media episode to: {}", resolved.display());
                file_path = Some(resolved.to_string_lossy().to_string());
            } else {
                // A player can still think the episode is downloaded: send it from its host.
                let (feed_url, username, password) =
                    crate::services::highlight_audio::feed_login(&state.db_pool, query.user_id, episode_id).await?;
                let login = crate::services::http::feed_credentials_for(&url, &feed_url, username.as_deref(), password.as_deref())
                    .map(|(user, password)| (user.to_string(), password.to_string()));
                let video = state.db_pool.episode_is_video(episode_id).await?;
                return super::media_stream::serve_remote_episode(&url, login.as_ref(), video, method, &headers).await;
            }
        }
    }

    if let Some(mut path) = file_path {
        debug!("Found file at: {}", path);
        if query.audio_only.unwrap_or(false) && !is_youtube && state.db_pool.episode_is_video(episode_id).await? {
            // Never fall back to the video here: a player could mix parts of the two files.
            path = crate::services::audio_only::sound_of(std::path::Path::new(&path))
                .await?
                .to_string_lossy()
                .to_string();
        }
        
        super::media_stream::serve_episode_file(&path, method, &headers).await
    } else {
        Err(AppError::not_found("Episode not found, or its file is missing"))
    }
}

/// Checks a stream-style `api_key` + `user_id` query: an RSS key (scoped keys only for their podcasts) or a regular
/// API key for that user (or the web key).
async fn authorize_stream_key(state: &crate::AppState, query: &StreamQuery, episode_id: i32) -> Result<(), AppError> {
    let api_key = &query.api_key;

    // Try RSS key validation FIRST (RSS keys are used in RSS feeds for streaming)
    let mut is_valid = false;
    let mut is_web_key = false;
    let mut key_user_id = None;

    debug!("Trying RSS key validation first");
    match state.db_pool.get_rss_key_if_valid(api_key, None).await {
        Ok(Some(rss_info)) => {
            // An RSS key only ever streams its own user's files, and a podcast-scoped key
            // only episodes from the podcasts it was issued for.
            if rss_info.user_id != query.user_id {
                return Err(AppError::forbidden("You do not have permission to access this episode"));
            }
            if !rss_info.podcast_ids.contains(&-1) {
                let is_youtube = query.source_type.as_deref() == Some("youtube");
                let podcast_id = state.db_pool
                    .get_podcast_id_from_episode(episode_id, query.user_id, is_youtube)
                    .await?;
                if !podcast_id.is_some_and(|id| rss_info.podcast_ids.contains(&id)) {
                    return Err(AppError::forbidden("This RSS key does not cover that episode"));
                }
            }
            is_valid = true;
        }
        Ok(None) => {
            debug!("Not an RSS key, trying regular API key");
        }
        Err(e) => {
            warn!("RSS key validation error: {}", e);
        }
    }

    // If not a valid RSS key, try regular API key validation
    if !is_valid {
        match validate_api_key(state, api_key).await {
            Ok(false) => debug!("Not a valid API key either"),
            Ok(true) => {
                // Try to get user_id, but don't fail if it errors (might be cached RSS key)
                match state.db_pool.get_user_id_from_api_key(api_key).await {
                    Ok(user_id) => {
                        info!("API key user_id: {}", user_id);
                        is_valid = true;
                        is_web_key = state.db_pool.is_web_key(api_key).await?;
                        key_user_id = Some(user_id);
                    }
                    Err(e) => {
                        warn!("Failed to get user_id for API key (might be RSS key): {}", e);
                    }
                }
            }
            Err(e) => {
                warn!("API key validation failed: {}", e);
            }
        }
    }

    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key or RSS key"));
    }
    
    // For regular API keys (not RSS keys), check user permissions
    if let Some(user_id) = key_user_id {
        if user_id != query.user_id && !is_web_key {
            return Err(AppError::forbidden("You do not have permission to access this episode"));
        }
    }

    Ok(())
}

/// The episode's finished generated transcript as SRT, authorised like `/stream/{episode_id}` so podcast apps
/// reading a Pinepods RSS feed can fetch it.
#[utoipa::path(
    get,
    path = "/stream_transcript/{episode_id}",
    tag = "podcasts",
    summary = "Generated transcript as SRT, authorised by an RSS or API key",
    params(StreamQuery, ("episode_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The transcript", content_type = "application/x-subrip"),
        (status = 401, description = "Invalid or missing key"),
        (status = 404, description = "No finished transcript for this episode"),
    ),
)]
pub async fn stream_transcript(
    State(state): State<crate::AppState>,
    Path(episode_id): Path<i32>,
    Query(query): Query<StreamQuery>,
) -> Result<axum::response::Response, AppError> {
    use crate::services::transcription::{export_episode_transcript, TranscriptFormat};
    authorize_stream_key(&state, &query, episode_id).await?;
    let is_youtube = query.source_type.as_deref() == Some("youtube");
    crate::handlers::require_episode_owner(&state, query.user_id, episode_id, is_youtube).await?;
    let media = MediaRef::new(episode_id, is_youtube);
    let body = export_episode_transcript(&state.db_pool, media, TranscriptFormat::Srt)
        .await
        .map_err(|e| AppError::internal(&e))?
        .ok_or_else(|| AppError::not_found("This episode has no finished transcript."))?;
    axum::response::Response::builder()
        .header(axum::http::header::CONTENT_TYPE, TranscriptFormat::Srt.content_type())
        .body(axum::body::Body::from(body))
        .map_err(|e| AppError::internal(&format!("Failed to build response: {}", e)))
}

/// An episode's chapters as Podcasting 2.0 JSON, authorised like `/stream/{episode_id}` so podcast
/// apps reading a Pinepods RSS feed can fetch them.
#[utoipa::path(
    get,
    path = "/stream_chapters/{episode_id}",
    tag = "podcasts",
    summary = "Chapters as Podcasting 2.0 JSON, authorised by an RSS or API key",
    description = "Those written in the podcast's feed, found in the audio file or made from the transcript.",
    params(StreamQuery, ("episode_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The chapters", content_type = "application/json+chapters"),
        (status = 401, description = "Invalid or missing key"),
        (status = 404, description = "No chapters for this episode"),
    ),
)]
pub async fn stream_chapters(
    State(state): State<crate::AppState>,
    Path(episode_id): Path<i32>,
    Query(query): Query<StreamQuery>,
) -> Result<axum::response::Response, AppError> {
    let none = || AppError::not_found("This episode has no chapters.");
    authorize_stream_key(&state, &query, episode_id).await?;
    if query.source_type.as_deref() == Some("youtube") {
        return Err(none());
    }
    crate::handlers::require_episode_owner(&state, query.user_id, episode_id, false).await?;
    let mut chapters = crate::services::people::store::episode_extras(&state.db_pool, episode_id).await?.inline_chapters;
    if chapters.is_empty() {
        let (_, stored) = crate::services::chapters::stored(&state, query.user_id, episode_id).await?.ok_or_else(none)?;
        chapters = stored.iter().map(serde_json::to_value).collect::<Result<_, _>>()?;
    }
    let body = serde_json::json!({ "version": "1.2.0", "chapters": chapters }).to_string();
    axum::response::Response::builder()
        .header(axum::http::header::CONTENT_TYPE, "application/json+chapters")
        .body(axum::body::Body::from(body))
        .map_err(|e| AppError::internal(&format!("Failed to build response: {}", e)))
}

// Get RSS key endpoint - get or create RSS key for user
#[utoipa::path(
    get,
    path = "/get_rss_key",
    tag = "podcasts",
    summary = "Get rss key",
    params(RssKeyQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_rss_key(
    State(state): State<crate::AppState>,
    headers: HeaderMap,
    Query(query): Query<RssKeyQuery>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - user can only get their own RSS key
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != query.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only get your own RSS key"));
    }

    // With a podcast_id, a key that only reads that podcast's feed; otherwise the user's key.
    let rss_key = match query.podcast_id {
        Some(podcast_id) => {
            if !state.db_pool.verify_podcast_belongs_to_user(podcast_id, query.user_id).await? {
                return Err(AppError::not_found("Podcast not found"));
            }
            state.db_pool.get_or_create_podcast_rss_key(query.user_id, podcast_id).await?
        }
        None => state.db_pool.get_or_create_user_rss_key(query.user_id).await?,
    };

    Ok(Json(serde_json::json!({
        "rss_key": rss_key
    })))
}

#[derive(Deserialize, utoipa::IntoParams)]
pub struct RssKeyQuery {
    pub user_id: i32,
    /// Return a key that only covers this podcast's feed.
    pub podcast_id: Option<i32>,
}

// Query struct for get_podcast_details_dynamic
#[derive(Deserialize, utoipa::IntoParams)]
pub struct PodcastDetailsQuery {
    pub user_id: i32,
    pub podcast_title: String,
    pub podcast_url: String,
    pub podcast_index_id: i32,
    pub added: bool,
    pub display_only: Option<bool>,
}

// Response struct for get_podcast_details_dynamic (matches ClickedFeedURL)
#[derive(Serialize, utoipa::ToSchema)]
pub struct ClickedFeedURLResponse {
    pub podcastid: i32,
    pub podcastname: String,
    pub feedurl: String,
    pub description: String,
    pub author: String,
    pub artworkurl: String,
    pub explicit: bool,
    pub episodecount: i32,
    pub categories: serde_json::Value,
    pub websiteurl: String,
    pub podcastindexid: i32,
    pub is_youtube: Option<bool>,
}

// Get podcast details dynamic endpoint
#[utoipa::path(
    get,
    path = "/get_podcast_details_dynamic",
    tag = "podcasts",
    summary = "Get podcast details dynamic",
    params(PodcastDetailsQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = ClickedFeedURLResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_podcast_details_dynamic(
    State(state): State<crate::AppState>,
    headers: HeaderMap,
    Query(query): Query<PodcastDetailsQuery>,
) -> Result<Json<ClickedFeedURLResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if key_id != query.user_id {
        return Err(AppError::forbidden("You can only view your own podcast details!"));
    }

    if query.added {
        // Get podcast from database if already added
        let podcast_id = state.db_pool.get_podcast_id_by_feed(query.user_id, &query.podcast_url, &query.podcast_title).await?;
        let details = state.db_pool.get_podcast_details_raw(query.user_id, podcast_id).await?;
        
        if let Some(details) = details {
            // Parse categories
            let categories = if let Some(cats_str) = details.get("categories").and_then(|v| v.as_str()) {
                if cats_str.starts_with('{') {
                    serde_json::from_str(cats_str).unwrap_or_else(|_| serde_json::json!({}))
                } else {
                    let categories_dict: serde_json::Map<String, serde_json::Value> = cats_str
                        .split(',')
                        .enumerate()
                        .map(|(i, cat)| (i.to_string(), serde_json::Value::String(cat.trim().to_string())))
                        .collect();
                    serde_json::Value::Object(categories_dict)
                }
            } else {
                serde_json::json!({})
            };

            Ok(Json(ClickedFeedURLResponse {
                podcastid: 0,
                podcastname: details.get("podcastname").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                feedurl: details.get("feedurl").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                description: details.get("description").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                author: details.get("author").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                artworkurl: details.get("artworkurl").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                explicit: details.get("explicit").and_then(|v| v.as_bool()).unwrap_or(false),
                episodecount: details.get("episodecount").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                categories,
                websiteurl: details.get("websiteurl").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                podcastindexid: details.get("podcastindexid").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                is_youtube: details.get("isyoutubechannel").and_then(|v| v.as_bool()),
            }))
        } else {
            return Err(AppError::not_found("Podcast not found"));
        }
    } else {
        // Get podcast values from feed if not added
        let podcast_values = state.db_pool.get_podcast_values_from_feed(&query.podcast_url, query.user_id, query.display_only.unwrap_or(false)).await?;
        
        let categories = if let Some(cats_str) = podcast_values.get("categories").and_then(|v| v.as_str()) {
            if cats_str.starts_with('{') {
                serde_json::from_str(cats_str).unwrap_or_else(|_| serde_json::json!({}))
            } else {
                let categories_dict: serde_json::Map<String, serde_json::Value> = cats_str
                    .split(',')
                    .enumerate()
                    .map(|(i, cat)| (i.to_string(), serde_json::Value::String(cat.trim().to_string())))
                    .collect();
                serde_json::Value::Object(categories_dict)
            }
        } else {
            serde_json::json!({})
        };

        Ok(Json(ClickedFeedURLResponse {
            podcastid: 0,
            podcastname: podcast_values.get("pod_title").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            feedurl: podcast_values.get("pod_feed_url").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            description: podcast_values.get("pod_description").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            author: podcast_values.get("pod_author").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            artworkurl: podcast_values.get("pod_artwork").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            explicit: podcast_values.get("pod_explicit").and_then(|v| v.as_bool()).unwrap_or(false),
            episodecount: podcast_values.get("pod_episode_count").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
            categories,
            websiteurl: podcast_values.get("pod_website").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            podcastindexid: query.podcast_index_id,
            is_youtube: Some(false),
        }))
    }
}

// Query struct for podpeople discovery passthrough
#[derive(Deserialize, utoipa::IntoParams)]
pub struct PodPeopleDiscoverQuery {
    pub kind: String,
    pub limit: Option<i32>,
}

// Proxy PodPeopleDB's JSON discovery endpoints (top-hosts, recent-hosts, popular-podcasts, stats)
// so the PinePods web app can surface a "Discover hosts" experience without talking to PodPeopleDB
// directly (PEOPLE_API_URL is backend-only). Returns the upstream JSON verbatim.
#[utoipa::path(
    get,
    path = "/podpeople/discover",
    tag = "podcasts",
    summary = "Get podpeople discover",
    params(PodPeopleDiscoverQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_podpeople_discover(
    State(state): State<crate::AppState>,
    headers: HeaderMap,
    Query(query): Query<PodPeopleDiscoverQuery>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Allowlist the upstream path so `kind` can't be used to hit arbitrary endpoints.
    let path = match query.kind.as_str() {
        "top-hosts" => "top-hosts",
        "recent-hosts" => "recent-hosts",
        "popular-podcasts" => "popular-podcasts",
        "stats" => "stats",
        _ => return Err(AppError::bad_request("Invalid discover kind")),
    };

    if !state.config.api.people_enabled {
        return Ok(Json(if path == "stats" { serde_json::json!({}) } else { serde_json::json!([]) }));
    }
    let people_url = crate::config::people_api_url();

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .unwrap_or_default();

    let mut req = client.get(&format!("{}/api/discover/{}", people_url, path));
    if let Some(limit) = query.limit {
        req = req.query(&[("limit", limit)]);
    }

    let response = req
        .send()
        .await
        .map_err(|e| AppError::external_error(&format!("Failed to fetch from podpeople: {}", e)))?;

    if !response.status().is_success() {
        // Graceful default: empty rather than an error so the UI just shows nothing.
        return Ok(Json(if path == "stats" {
            serde_json::json!({})
        } else {
            serde_json::json!([])
        }));
    }

    let data: serde_json::Value = response
        .json()
        .await
        .map_err(|e| AppError::external_error(&format!("Failed to parse podpeople response: {}", e)))?;

    Ok(Json(data))
}

// Request struct for update_feed_cutoff_days
#[derive(Deserialize, utoipa::ToSchema)]
pub struct UpdateFeedCutoffDaysData {
    pub podcast_id: i32,
    pub user_id: i32,
    pub feed_cutoff_days: i32,
}

// Update feed cutoff days endpoint
#[utoipa::path(
    post,
    path = "/update_feed_cutoff_days",
    tag = "podcasts",
    summary = "Update feed cutoff days",
    request_body = UpdateFeedCutoffDaysData,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn update_feed_cutoff_days(
    State(state): State<crate::AppState>,
    headers: HeaderMap,
    Json(data): Json<UpdateFeedCutoffDaysData>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check if the provided API key is the web key
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    // Allow the action if the API key belongs to the user or it's the web API key
    if key_id == data.user_id || is_web_key {
        let success = state.db_pool.update_feed_cutoff_days(data.podcast_id, data.user_id, data.feed_cutoff_days).await?;
        if success {
            Ok(Json(serde_json::json!({"detail": "Feed cutoff days updated successfully!"})))
        } else {
            Err(AppError::bad_request("Error updating feed cutoff days"))
        }
    } else {
        Err(AppError::forbidden("You can only modify settings of your own podcasts!"))
    }
}

// Query struct for fetch_podcast_feed
#[derive(Deserialize, utoipa::IntoParams)]
pub struct FetchPodcastFeedQuery {
    pub podcast_feed: String,
}

// Fetch podcast feed endpoint - returns parsed episode data using feed-rs
#[utoipa::path(
    get,
    path = "/fetch_podcast_feed",
    tag = "podcasts",
    summary = "Fetch podcast feed",
    params(FetchPodcastFeedQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn fetch_podcast_feed(
    State(state): State<crate::AppState>,
    headers: HeaderMap,
    Query(query): Query<FetchPodcastFeedQuery>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    let user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    // Parse feed and extract episodes using feed-rs (same logic as add_episodes but without DB insertion)
    let episodes = state.db_pool.parse_feed_episodes(&query.podcast_feed, user_id).await
        .map_err(|e| AppError::external_error(&format!("Failed to parse podcast feed: {}", e)))?;
    
    Ok(Json(serde_json::json!({ "episodes": episodes })))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct RefreshPodcastDetailsRequest {
    pub podcast_id: i32,
    /// Also hand the details the user edited (name, artwork, ...) back to the feed.
    #[serde(default)]
    pub reset_edits: bool,
}

#[utoipa::path(
    post,
    path = "/refresh_podcast_details",
    tag = "podcasts",
    summary = "Refresh a podcast's details from its feed",
    description = "Reads the podcast's feed in full now, even if it looks unchanged, and updates its name, artwork, author, description, website and episodes. Details the user edited are kept unless `reset_edits` is set.",
    request_body = RefreshPodcastDetailsRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = UpdatePodcastInfoResponse),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "No such podcast"),
    ),
)]
pub async fn refresh_podcast_details(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<RefreshPodcastDetailsRequest>,
) -> Result<Json<UpdatePodcastInfoResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    let user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if !crate::handlers::refresh::refresh_podcast_details(&state, user_id, request.podcast_id, request.reset_edits).await? {
        return Err(AppError::not_found("Podcast not found"));
    }
    Ok(Json(UpdatePodcastInfoResponse { success: true, message: "Podcast details refreshed".to_string() }))
}

// Handler for updating podcast basic info (URL, username, password)
#[utoipa::path(
    put,
    path = "/update_podcast_info",
    tag = "podcasts",
    summary = "Update podcast info",
    request_body = UpdatePodcastInfoRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = UpdatePodcastInfoResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn update_podcast_info(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<UpdatePodcastInfoRequest>,
) -> Result<Json<UpdatePodcastInfoResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization - users can only modify their own podcasts
    let requesting_user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    if !check_user_access(&state, &api_key, request.user_id).await? {
        return Err(AppError::forbidden("You can only modify your own podcasts!"));
    }

    if request.user_id != requesting_user_id {
        return Err(AppError::forbidden("You can only modify your own podcasts!"));
    }

    // Validate that at least one field is being updated
    if request.feed_url.is_none() && request.username.is_none() && request.password.is_none() 
        && request.podcast_name.is_none() && request.description.is_none() && request.author.is_none()
        && request.artwork_url.is_none() && request.website_url.is_none() && request.podcast_index_id.is_none() {
        return Ok(Json(UpdatePodcastInfoResponse {
            success: false,
            message: "No fields provided to update".to_string(),
        }));
    }

    // Details changed by hand stay as the user set them when the feed changes.
    let edits: Vec<(&str, &str)> = [
        ("podcastname", &request.podcast_name),
        ("description", &request.description),
        ("author", &request.author),
        ("artworkurl", &request.artwork_url),
        ("websiteurl", &request.website_url),
    ]
    .into_iter()
    .filter_map(|(col, v)| v.as_deref().map(|v| (col, v)))
    .collect();
    state.db_pool.mark_metadata_edited(request.podcast_id, request.user_id, &edits).await?;

    // Update the podcast info
    let success = state.db_pool.update_podcast_info(
        request.podcast_id,
        request.user_id,
        request.feed_url,
        request.username,
        request.password,
        request.podcast_name,
        request.description,
        request.author,
        request.artwork_url,
        request.website_url,
        request.podcast_index_id,
    ).await?;

    if success {
        Ok(Json(UpdatePodcastInfoResponse {
            success: true,
            message: "Podcast updated successfully".to_string(),
        }))
    } else {
        Ok(Json(UpdatePodcastInfoResponse {
            success: false,
            message: "Podcast not found or no changes made".to_string(),
        }))
    }
}

// Request/Response structs for podcast merging
#[derive(Serialize, Deserialize, Debug, utoipa::ToSchema)]
pub struct MergePodcastsRequest {
    pub secondary_podcast_ids: Vec<i32>,
}

#[derive(Serialize, Deserialize, Debug, utoipa::ToSchema)]
pub struct MergePodcastsResponse {
    pub success: bool,
    pub message: String,
}

#[derive(Serialize, Deserialize, Debug, utoipa::ToSchema)]
pub struct UnmergePodcastResponse {
    pub success: bool,
    pub message: String,
}

#[derive(Serialize, Deserialize, Debug, utoipa::ToSchema)]
pub struct MergedPodcastsResponse {
    pub merged_podcast_ids: Vec<i32>,
}

// Merge podcasts endpoint
#[utoipa::path(
    post,
    path = "/{podcast_id}/merge",
    tag = "podcasts",
    summary = "Merge podcasts",
    params(("podcast_id" = i32, Path)),
    request_body = MergePodcastsRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = MergePodcastsResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn merge_podcasts(
    Path(primary_podcast_id): Path<i32>,
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<MergePodcastsRequest>,
) -> Result<Json<MergePodcastsResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Get user ID from API key
    let user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    // Validate request
    if request.secondary_podcast_ids.is_empty() {
        return Ok(Json(MergePodcastsResponse {
            success: false,
            message: "No secondary podcasts provided".to_string(),
        }));
    }

    // Check if primary podcast is in secondary list
    if request.secondary_podcast_ids.contains(&primary_podcast_id) {
        return Ok(Json(MergePodcastsResponse {
            success: false,
            message: "Cannot merge a podcast with itself".to_string(),
        }));
    }

    // Perform the merge
    match state.db_pool.merge_podcasts(primary_podcast_id, &request.secondary_podcast_ids, user_id).await {
        Ok(()) => Ok(Json(MergePodcastsResponse {
            success: true,
            message: format!("Successfully merged {} podcasts", request.secondary_podcast_ids.len()),
        })),
        Err(e) => Ok(Json(MergePodcastsResponse {
            success: false,
            message: format!("Failed to merge podcasts: {}", e),
        })),
    }
}

// Unmerge podcast endpoint
#[utoipa::path(
    post,
    path = "/{podcast_id}/unmerge/{target_podcast_id}",
    tag = "podcasts",
    summary = "Unmerge podcast",
    params(("podcast_id" = i32, Path), ("target_podcast_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = UnmergePodcastResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn unmerge_podcast(
    Path((primary_podcast_id, target_podcast_id)): Path<(i32, i32)>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<UnmergePodcastResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Get user ID from API key
    let user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    // Perform the unmerge
    match state.db_pool.unmerge_podcast(primary_podcast_id, target_podcast_id, user_id).await {
        Ok(()) => Ok(Json(UnmergePodcastResponse {
            success: true,
            message: "Successfully unmerged podcast".to_string(),
        })),
        Err(e) => Ok(Json(UnmergePodcastResponse {
            success: false,
            message: format!("Failed to unmerge podcast: {}", e),
        })),
    }
}

// Get merged podcasts endpoint
#[utoipa::path(
    get,
    path = "/{podcast_id}/merged",
    tag = "podcasts",
    summary = "Get merged podcasts",
    params(("podcast_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = MergedPodcastsResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_merged_podcasts(
    Path(podcast_id): Path<i32>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<MergedPodcastsResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Get user ID from API key
    let user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    crate::handlers::require_podcast_owner(&state, user_id, podcast_id).await?;

    // Get merged podcast IDs
    let merged_ids = state.db_pool.get_merged_podcast_ids(podcast_id).await?;
    
    Ok(Json(MergedPodcastsResponse {
        merged_podcast_ids: merged_ids,
    }))
}

#[derive(Deserialize, Debug, utoipa::IntoParams)]
pub struct ProxySearchParams {
    pub query: String,
    pub index: String,
    #[serde(default)]
    pub search_type: Option<String>,
}

// Proxy podcast/iTunes/YouTube/person search through the backend so the
// browser (and mobile clients) never need to reach SEARCH_API_URL directly.
// SEARCH_API_URL can therefore be an internal-only Docker hostname.
#[utoipa::path(
    get,
    path = "/proxy_search",
    tag = "podcasts",
    summary = "Proxy search",
    params(ProxySearchParams),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 400, description = "Empty search"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 503, description = "The search service isn't reachable or answered with an error"),
    ),
)]
pub async fn proxy_search(
    Query(params): Query<ProxySearchParams>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;

    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }
    require_search(&state)?;

    if params.query.trim().is_empty() {
        return Err(AppError::bad_request("Enter something to search for"));
    }

    let search_api_url = crate::config::search_api_url();

    // Forward params via reqwest's query builder so encoding is handled for us.
    let mut query_params: Vec<(&str, String)> = vec![
        ("query", params.query.clone()),
        ("index", params.index.clone()),
    ];
    if let Some(search_type) = params.search_type.clone() {
        query_params.push(("search_type", search_type));
    }

    let response = reqwest::Client::new()
        .get(&search_api_url)
        .query(&query_params)
        .send()
        .await
        .map_err(|e| search_unreachable(&search_api_url, e))?;

    if !response.status().is_success() {
        return Err(search_failed(&search_api_url, response.status()));
    }

    let body: serde_json::Value = response
        .json()
        .await
        .map_err(|e| AppError::external_error(&format!("Failed to parse search response: {}", e)))?;

    Ok(Json(body))
}

/// `SEARCH_ENABLED=false`: refuse before calling anything.
fn require_search(state: &AppState) -> Result<(), AppError> {
    if state.config.api.search_enabled {
        Ok(())
    } else {
        Err(AppError::service_unavailable("Search is turned off on this server".to_string()))
    }
}

/// The search service didn't answer: a 503 naming it, so clients can say so.
fn search_unreachable(url: &str, e: reqwest::Error) -> AppError {
    tracing::warn!("Search service {} unreachable: {}", url, e);
    AppError::service_unavailable(format!("The search service isn't reachable ({}): {}", service_host(url), e.without_url()))
}

/// The search service answered with an error status.
fn search_failed(url: &str, status: reqwest::StatusCode) -> AppError {
    tracing::warn!("Search service {} answered HTTP {}", url, status);
    AppError::service_unavailable(format!("The search service ({}) answered with an error: HTTP {}", service_host(url), status.as_u16()))
}

fn service_host(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| u.port().map_or_else(|| h.to_string(), |p| format!("{h}:{p}"))))
        .unwrap_or_else(|| url.to_string())
}

// Derive a sibling search-service endpoint URL from SEARCH_API_URL, which by
// convention ends in "/api/search" (e.g. https://search.pinepods.online/api/search).
// Lets discovery calls (trending/categories) reuse the same internal host config.
pub fn search_service_url(endpoint: &str) -> String {
    crate::config::search_api_url().replace("/api/search", endpoint)
}

#[derive(Deserialize, Debug, utoipa::IntoParams)]
pub struct ProxyTrendingParams {
    #[serde(default)]
    pub cat: Option<String>,
    #[serde(default)]
    pub notcat: Option<String>,
    #[serde(default)]
    pub lang: Option<String>,
    #[serde(default)]
    pub max: Option<u32>,
    #[serde(default)]
    pub since: Option<i64>,
}

// Proxy PodcastIndex trending through the backend so browsers/mobile never reach
// SEARCH_API_URL directly. Powers the Discover page's category-filtered trending rows.
#[utoipa::path(
    get,
    path = "/proxy_trending",
    tag = "podcasts",
    summary = "Proxy trending podcasts",
    params(ProxyTrendingParams),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn proxy_trending(
    Query(params): Query<ProxyTrendingParams>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;

    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }
    require_search(&state)?;

    let url = search_service_url("/api/trending");

    let mut query_params: Vec<(&str, String)> = Vec::new();
    if let Some(v) = params.cat.filter(|s| !s.is_empty()) {
        query_params.push(("cat", v));
    }
    if let Some(v) = params.notcat.filter(|s| !s.is_empty()) {
        query_params.push(("notcat", v));
    }
    if let Some(v) = params.lang.filter(|s| !s.is_empty()) {
        query_params.push(("lang", v));
    }
    if let Some(v) = params.max {
        query_params.push(("max", v.to_string()));
    }
    if let Some(v) = params.since {
        query_params.push(("since", v.to_string()));
    }

    let response = reqwest::Client::new()
        .get(&url)
        .query(&query_params)
        .send()
        .await
        .map_err(|e| search_unreachable(&url, e))?;

    if !response.status().is_success() {
        return Err(search_failed(&url, response.status()));
    }

    let body: serde_json::Value = response
        .json()
        .await
        .map_err(|e| AppError::external_error(&format!("Failed to parse trending response: {}", e)))?;

    Ok(Json(body))
}

#[derive(Deserialize, Debug, utoipa::IntoParams)]
pub struct ProxyEpisodesParams {
    /// Comma-separated PodcastIndex feed ids (at most 200).
    pub feeds: String,
    #[serde(default)]
    pub max: Option<u32>,
    #[serde(default)]
    pub since: Option<i64>,
}

// Proxy PodcastIndex /episodes/byfeedid for several feeds: their newest episodes, newest
// first. Powers the Discover page's playable episode rows.
#[utoipa::path(
    get,
    path = "/proxy_episodes",
    tag = "podcasts",
    summary = "Proxy recent episodes of several podcasts",
    params(ProxyEpisodesParams),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 400, description = "No feed ids"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 503, description = "The search service isn't reachable or answered with an error"),
    ),
)]
pub async fn proxy_episodes(
    Query(params): Query<ProxyEpisodesParams>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::unauthorized("Invalid API key"));
    }
    require_search(&state)?;

    let feeds: Vec<&str> = params
        .feeds
        .split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_digit()))
        .take(200)
        .collect();
    if feeds.is_empty() {
        return Err(AppError::bad_request("List one or more feed ids"));
    }

    let url = search_service_url("/api/episodes");
    let mut query_params: Vec<(&str, String)> = vec![("feeds", feeds.join(","))];
    if let Some(v) = params.max {
        query_params.push(("max", v.min(200).to_string()));
    }
    if let Some(v) = params.since {
        query_params.push(("since", v.to_string()));
    }

    let response = reqwest::Client::new()
        .get(&url)
        .query(&query_params)
        .send()
        .await
        .map_err(|e| search_unreachable(&url, e))?;
    if !response.status().is_success() {
        return Err(search_failed(&url, response.status()));
    }
    let body: serde_json::Value = response
        .json()
        .await
        .map_err(|e| AppError::external_error(&format!("Failed to parse episodes response: {}", e)))?;
    Ok(Json(body))
}

// Proxy PodcastIndex /categories/list. Powers the Discover page's "Browse by category" chips.
#[utoipa::path(
    get,
    path = "/proxy_categories",
    tag = "podcasts",
    summary = "Proxy podcast categories",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn proxy_categories(
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;

    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }
    require_search(&state)?;

    let url = search_service_url("/api/categories");

    let response = reqwest::Client::new()
        .get(&url)
        .send()
        .await
        .map_err(|e| search_unreachable(&url, e))?;

    if !response.status().is_success() {
        return Err(search_failed(&url, response.status()));
    }

    let body: serde_json::Value = response
        .json()
        .await
        .map_err(|e| AppError::external_error(&format!("Failed to parse categories response: {}", e)))?;

    Ok(Json(body))
}

#[derive(Deserialize, Debug, utoipa::IntoParams)]
pub struct RecommendationsParams {
    #[serde(default)]
    pub refresh: Option<bool>,
    #[serde(default)]
    pub limit: Option<usize>,
}

// Personalized "podcasts you might like" for the Discover page (#103). Builds a taste
// profile from the user's subscriptions + engagement, generates PodcastIndex trending
// candidates, and cosine-ranks them (see services::recommendations). Results are cached
// per user for 24h; pass ?refresh=1 to force a recompute. Falls back to an empty list for
// users with no subscriptions (the Discover page still shows plain trending in that case).
#[utoipa::path(
    get,
    path = "/recommendations",
    tag = "podcasts",
    summary = "Personalized podcast recommendations",
    params(RecommendationsParams),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = Vec<crate::models::RecommendedPodcast>),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_recommendations(
    Query(params): Query<RecommendationsParams>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<Vec<crate::models::RecommendedPodcast>>, AppError> {
    let api_key = extract_api_key(&headers)?;

    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    let user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let limit = params.limit.unwrap_or(24).clamp(1, 100);
    let refresh = params.refresh.unwrap_or(false);

    // Serve a fresh cache (<24h) unless a refresh was explicitly requested.
    if !refresh {
        if let Some(json) = state.db_pool.get_recommendation_cache(user_id, 24).await? {
            if let Ok(cached) =
                serde_json::from_str::<Vec<crate::models::RecommendedPodcast>>(&json)
            {
                return Ok(Json(cached));
            }
        }
    }

    let recs =
        crate::services::recommendations::generate_recommendations(&state.db_pool, user_id, limit)
            .await?;

    // Best-effort cache write; a failure here shouldn't fail the request.
    if let Ok(json) = serde_json::to_string(&recs) {
        if let Err(e) = state.db_pool.upsert_recommendation_cache(user_id, &json).await {
            tracing::warn!("Failed to cache recommendations for user {}: {}", user_id, e);
        }
    }

    Ok(Json(recs))
}