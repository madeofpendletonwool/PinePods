// Changing several of a user's podcasts at once.

use axum::{extract::State, http::HeaderMap, response::Json};
use serde::{Deserialize, Serialize};

use crate::{
    error::{AppError, AppResult},
    handlers::{extract_api_key, require_podcast_owner, require_valid_api_key},
    services::sync::SyncOrigin,
    AppState,
};

const MAX_CATEGORY_CHARS: usize = 100;
const MAX_PODCASTS: usize = 1000;

/// The podcasts to change and what to change. Settings left out stay as they are.
#[derive(Deserialize, Default, utoipa::ToSchema)]
pub struct BulkPodcastUpdate {
    pub podcast_ids: Vec<i32>,
    pub favorite: Option<bool>,
    /// Added to the podcasts that don't have it yet.
    pub add_category: Option<String>,
    /// Download new episodes to the server.
    pub auto_download: Option<bool>,
    /// Add new episodes to the queue.
    pub auto_queue: Option<bool>,
    /// Refresh the podcasts on schedule.
    pub auto_refresh: Option<bool>,
    /// Show new episodes in the inbox.
    pub inbox: Option<bool>,
    /// Send notifications for new episodes.
    pub notifications: Option<bool>,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct BulkPodcastIds {
    pub podcast_ids: Vec<i32>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct BulkPodcastResult {
    /// The podcasts that were changed or removed.
    pub podcast_ids: Vec<i32>,
}

/// The caller, and the podcasts without repeats. 400 for too many, and 404 before anything changes when one of them isn't
/// the caller's.
async fn check(state: &AppState, headers: &HeaderMap, mut podcast_ids: Vec<i32>) -> AppResult<(i32, Vec<i32>)> {
    let api_key = extract_api_key(headers)?;
    require_valid_api_key(state, &api_key).await?;
    let user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if podcast_ids.len() > MAX_PODCASTS {
        return Err(AppError::bad_request(format!("At most {MAX_PODCASTS} podcasts at once")));
    }
    podcast_ids.sort_unstable();
    podcast_ids.dedup();
    for &id in &podcast_ids {
        require_podcast_owner(state, user_id, id).await?;
    }
    Ok((user_id, podcast_ids))
}

#[utoipa::path(
    post,
    path = "/podcasts/bulk_update",
    tag = "podcasts",
    summary = "Change settings of several podcasts",
    request_body = BulkPodcastUpdate,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = BulkPodcastResult),
        (status = 400, description = "Invalid category, or more than 1000 podcasts"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "One of the podcasts isn't yours; nothing was changed"),
    ),
)]
pub async fn bulk_update_podcasts(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<BulkPodcastUpdate>,
) -> Result<Json<BulkPodcastResult>, AppError> {
    let (user_id, podcast_ids) = check(&state, &headers, request.podcast_ids).await?;
    let category = request.add_category.as_deref().map(str::trim);
    if category.is_some_and(|c| c.is_empty() || c.chars().count() > MAX_CATEGORY_CHARS) {
        return Err(AppError::bad_request(format!("A category needs 1 to {MAX_CATEGORY_CHARS} characters")));
    }
    if request.auto_download.is_some() {
        // Turned off on a demo, like the setting of one podcast.
        crate::services::demo::ensure_allowed(&state)?;
    }
    let db = &state.db_pool;
    for &id in &podcast_ids {
        if let Some(on) = request.favorite {
            db.toggle_podcast_favorite(user_id, id, on).await?;
        }
        if let Some(category) = category {
            db.add_category(id, user_id, category).await?;
        }
        if let Some(on) = request.auto_download {
            db.enable_auto_download(id, on, user_id).await?;
        }
        if let Some(on) = request.auto_queue {
            db.enable_auto_queue(id, on, user_id).await?;
        }
        if let Some(on) = request.auto_refresh {
            db.set_auto_refresh(id, user_id, on).await?;
        }
        if let Some(on) = request.inbox {
            db.set_podcast_inbox(id, user_id, on).await?;
        }
        if let Some(on) = request.notifications {
            db.toggle_podcast_notifications(user_id, id, on).await?;
        }
    }
    Ok(Json(BulkPodcastResult { podcast_ids }))
}

#[utoipa::path(
    post,
    path = "/podcasts/bulk_remove",
    tag = "podcasts",
    summary = "Unsubscribe from several podcasts",
    request_body = BulkPodcastIds,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = BulkPodcastResult),
        (status = 400, description = "More than 1000 podcasts"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "One of the podcasts isn't yours; nothing was removed"),
    ),
)]
pub async fn bulk_remove_podcasts(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<BulkPodcastIds>,
) -> Result<Json<BulkPodcastResult>, AppError> {
    let (user_id, podcast_ids) = check(&state, &headers, request.podcast_ids).await?;
    for &id in &podcast_ids {
        state.db_pool.remove_podcast_id(id, user_id, SyncOrigin::Pinepods).await?;
    }
    Ok(Json(BulkPodcastResult { podcast_ids }))
}
