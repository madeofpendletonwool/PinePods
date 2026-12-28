//! Search by meaning: its switch, how far its index is, and deleting that. For admins.

use axum::{extract::State, http::HeaderMap, response::Json};
use serde::Deserialize;

use crate::{
    error::{AppError, AppResult},
    handlers::{extract_api_key, require_valid_api_key},
    services::semantic::{self, SemanticStatus},
    AppState,
};

async fn require_admin(state: &AppState, headers: &HeaderMap) -> AppResult<()> {
    let api_key = extract_api_key(headers)?;
    require_valid_api_key(state, &api_key).await?;
    let user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if !state.db_pool.user_admin_check(user_id).await? {
        return Err(AppError::forbidden("Admin access required."));
    }
    Ok(())
}

#[utoipa::path(
    get,
    path = "/semantic_search",
    tag = "settings",
    summary = "Whether transcripts are searched by meaning, and how far their index is (admin)",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = SemanticStatus),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Admin access required"),
    ),
)]
pub async fn semantic_status(State(state): State<AppState>, headers: HeaderMap) -> AppResult<Json<SemanticStatus>> {
    require_admin(&state, &headers).await?;
    Ok(Json(semantic::status(&state).await?))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct SemanticSearchRequest {
    pub enabled: bool,
    /// When turning it off, delete the index too. Otherwise it's kept for when it's turned on again.
    #[serde(default)]
    pub delete_index: bool,
}

#[utoipa::path(
    post,
    path = "/semantic_search",
    tag = "settings",
    summary = "Turn searching transcripts by meaning on or off (admin)",
    description = "Turned on, transcripts are indexed in the background by the embedding model of the AI container.",
    request_body = SemanticSearchRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = SemanticStatus),
        (status = 400, description = "The AI container isn't connected or too old"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Admin access required"),
    ),
)]
pub async fn update_semantic(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SemanticSearchRequest>,
) -> AppResult<Json<SemanticStatus>> {
    require_admin(&state, &headers).await?;
    if request.enabled && semantic::Embedder::current(&state).is_none() {
        return Err(AppError::bad_request("Searching by meaning needs a connected, up-to-date AI container."));
    }
    semantic::set_enabled(&state, request.enabled, request.delete_index).await?;
    Ok(Json(semantic::status(&state).await?))
}

#[utoipa::path(
    delete,
    path = "/semantic_search",
    tag = "settings",
    summary = "Delete the index for searching transcripts by meaning (admin)",
    description = "While searching by meaning is on, the index is made again.",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = SemanticStatus),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Admin access required"),
    ),
)]
pub async fn delete_semantic_index(State(state): State<AppState>, headers: HeaderMap) -> AppResult<Json<SemanticStatus>> {
    require_admin(&state, &headers).await?;
    state.db_pool.delete_semantic_index().await?;
    Ok(Json(semantic::status(&state).await?))
}
