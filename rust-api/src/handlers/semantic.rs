//! Search by meaning: its switch, its embedding model, how far its index is, and deleting that, for
//! admins; and which podcasts are indexed, when an admin leaves that to their listeners.

use axum::{
    extract::{Query, State},
    http::HeaderMap,
    response::Json,
};
use serde::{Deserialize, Serialize};

use crate::{
    error::{AppError, AppResult},
    handlers::{extract_api_key, require_podcast_owner, require_valid_api_key},
    services::semantic::{self, ModelChange, SemanticStatus},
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
    /// Index only podcasts that were chosen with `/podcast_semantic_search`, and remove what's
    /// indexed of others. Left as it is when absent.
    #[serde(default)]
    pub chosen_only: Option<bool>,
}

#[utoipa::path(
    post,
    path = "/semantic_search",
    tag = "settings",
    summary = "Turn searching transcripts by meaning on or off (admin)",
    description = "Turned on, transcripts are indexed in the background.",
    request_body = SemanticSearchRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = SemanticStatus),
        (status = 400, description = "There's no embedding model: the AI container isn't connected or too old, and no remote one is set up"),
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
    if request.enabled {
        let settings = state.db_pool.semantic_settings().await?;
        // One that's on already can be changed while its model is away.
        if !settings.enabled && semantic::Embedder::current(&state, &settings.model).await.is_none() {
            return Err(AppError::bad_request("Searching by meaning needs a connected, up-to-date AI container or a remote embedding model."));
        }
    }
    semantic::set_enabled(&state, request.enabled, request.chosen_only, request.delete_index).await?;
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

#[utoipa::path(
    post,
    path = "/semantic_search/model",
    tag = "settings",
    summary = "Choose the embedding model for searching transcripts by meaning (admin)",
    description = "The AI container's own, or one of an OpenAI-compatible server. All indexed transcripts, uploaded ones included, and all questions are then sent to that server. It's tried before anything is saved.",
    request_body = ModelChange,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = SemanticStatus),
        (status = 400, description = "Something is missing, or the server doesn't work"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Admin access required"),
        (status = 409, description = "It would replace the index; send `rebuild` to confirm"),
    ),
)]
pub async fn update_semantic_model(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(change): Json<ModelChange>,
) -> AppResult<Json<SemanticStatus>> {
    require_admin(&state, &headers).await?;
    semantic::set_model(&state, change).await?;
    Ok(Json(semantic::status(&state).await?))
}

#[derive(Deserialize, utoipa::IntoParams)]
pub struct PodcastChoiceQuery {
    pub podcast_id: i32,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct PodcastChoice {
    /// There's a choice: transcripts are searched by meaning, but only those of chosen podcasts.
    pub available: bool,
    pub enabled: bool,
}

#[utoipa::path(
    get,
    path = "/podcast_semantic_search",
    tag = "settings",
    summary = "Whether a podcast is chosen to be searched by meaning",
    params(PodcastChoiceQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = PodcastChoice),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "Not one of your podcasts"),
    ),
)]
pub async fn podcast_semantic(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<PodcastChoiceQuery>,
) -> AppResult<Json<PodcastChoice>> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    let user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    require_podcast_owner(&state, user_id, query.podcast_id).await?;
    let settings = state.db_pool.semantic_settings().await?;
    Ok(Json(PodcastChoice {
        available: settings.enabled && settings.chosen_only && state.ai_available.is_enabled(),
        enabled: state.db_pool.podcast_chosen_for_meaning(query.podcast_id).await?,
    }))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct PodcastChoiceRequest {
    pub podcast_id: i32,
    pub enabled: bool,
}

#[utoipa::path(
    post,
    path = "/podcast_semantic_search",
    tag = "settings",
    summary = "Choose a podcast to be searched by meaning, or not",
    description = "Only matters while an admin limited searching by meaning to chosen podcasts. A podcast is indexed once anyone who follows it chose it.",
    request_body = PodcastChoiceRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "Not one of your podcasts"),
    ),
)]
pub async fn choose_podcast_semantic(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<PodcastChoiceRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    let user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    require_podcast_owner(&state, user_id, request.podcast_id).await?;
    state.db_pool.choose_podcast_for_meaning(request.podcast_id, user_id, request.enabled).await?;
    Ok(Json(serde_json::json!({ "detail": "Search by meaning updated." })))
}
