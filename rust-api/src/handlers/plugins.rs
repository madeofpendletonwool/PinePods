//! Plugins as their users and admins manage them (`/api/data/plugins`, with an API key), and what
//! a plugin can ask about itself (`/api/plugin/v1/me`, with its token).

use axum::{
    extract::{Path, State},
    http::HeaderMap,
    response::Json,
};
use serde::{Deserialize, Serialize};

use crate::{
    error::{AppError, AppResult},
    handlers::{extract_api_key, require_admin, require_valid_api_key},
    services::plugins::{self, Plugin, Scope},
    AppState,
};

pub(super) async fn signed_in(state: &AppState, headers: &HeaderMap) -> AppResult<i32> {
    let api_key = extract_api_key(headers)?;
    require_valid_api_key(state, &api_key).await?;
    state.db_pool.get_user_id_from_api_key(&api_key).await
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct PluginList {
    pub plugins: Vec<Plugin>,
    /// How many a user can have.
    pub limit: i64,
}

#[utoipa::path(
    get,
    path = "/plugins",
    tag = "plugins",
    summary = "Your plugins",
    description = "Never includes a token: a token is only shown when its plugin is created.",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = PluginList),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn list_plugins(State(state): State<AppState>, headers: HeaderMap) -> AppResult<Json<PluginList>> {
    let user_id = signed_in(&state, &headers).await?;
    Ok(Json(PluginList { plugins: plugins::db::list(&state.db_pool, Some(user_id)).await?, limit: plugins::MAX_PER_USER }))
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreatePlugin {
    /// What to call it: 1 to 64 characters.
    #[schema(example = "Music Assistant")]
    pub name: String,
    /// What it may do; at least one.
    #[schema(min_items = 1)]
    pub scopes: Vec<Scope>,
}

/// A new plugin. This is the only time its token can be read.
#[derive(Serialize, utoipa::ToSchema)]
pub struct CreatedPlugin {
    pub plugin: Plugin,
    /// Sent by the plugin as `Authorization: Bearer <token>`.
    pub token: String,
}

#[utoipa::path(
    post,
    path = "/plugins",
    tag = "plugins",
    summary = "Create a plugin",
    description = "The plugin acts for you, within the scopes you give it. The answer holds its token, which can't be shown again.",
    request_body = CreatePlugin,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Created", body = CreatedPlugin),
        (status = 400, description = "Unusable name, or no scopes"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Plugins are turned off"),
        (status = 409, description = "You have as many plugins as you can"),
        (status = 422, description = "Unknown scope"),
    ),
)]
pub async fn create_plugin(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreatePlugin>,
) -> AppResult<Json<CreatedPlugin>> {
    let user_id = signed_in(&state, &headers).await?;
    let (plugin, token) = plugins::create(&state, user_id, &request.name, &request.scopes).await?;
    Ok(Json(CreatedPlugin { plugin, token }))
}

#[utoipa::path(
    delete,
    path = "/plugins/{plugin_id}",
    tag = "plugins",
    summary = "Revoke a plugin",
    description = "Its token stops working and its connections are closed at once. Admins can revoke anyone's.",
    params(("plugin_id" = i32, Path, description = "Plugin ID")),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Revoked", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "You have no such plugin"),
    ),
)]
pub async fn revoke_plugin(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(plugin_id): Path<i32>,
) -> AppResult<Json<serde_json::Value>> {
    let user_id = signed_in(&state, &headers).await?;
    let anyones = state.db_pool.user_admin_check(user_id).await?;
    if !plugins::revoke(&state, plugin_id, (!anyones).then_some(user_id)).await? {
        return Err(AppError::not_found("Plugin not found"));
    }
    Ok(Json(serde_json::json!({ "success": true })))
}

/// The switch, and everyone's plugins.
#[derive(Serialize, utoipa::ToSchema)]
pub struct PluginAdmin {
    pub enabled: bool,
    pub plugins: Vec<Plugin>,
}

async fn admin_view(state: &AppState) -> AppResult<Json<PluginAdmin>> {
    Ok(Json(PluginAdmin { enabled: plugins::db::enabled(&state.db_pool).await?, plugins: plugins::db::list(&state.db_pool, None).await? }))
}

#[utoipa::path(
    get,
    path = "/plugins/admin",
    tag = "plugins",
    summary = "Whether plugins are on, and everyone's plugins",
    description = "Admin only. Never includes a token.",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = PluginAdmin),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Not an admin"),
    ),
)]
pub async fn get_plugin_admin(State(state): State<AppState>, headers: HeaderMap) -> AppResult<Json<PluginAdmin>> {
    require_admin(&state, &headers).await?;
    admin_view(&state).await
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct SetPluginsEnabled {
    pub enabled: bool,
}

#[utoipa::path(
    put,
    path = "/plugins/admin",
    tag = "plugins",
    summary = "Turn plugins on or off",
    description = "Admin only. Turning them off closes every plugin's connections and refuses their tokens until they're turned on again.",
    request_body = SetPluginsEnabled,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = PluginAdmin),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Not an admin"),
    ),
)]
pub async fn set_plugin_admin(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SetPluginsEnabled>,
) -> AppResult<Json<PluginAdmin>> {
    let user_id = require_admin(&state, &headers).await?;
    plugins::set_enabled(&state, request.enabled).await?;
    tracing::info!("User {} turned plugins {}", user_id, if request.enabled { "on" } else { "off" });
    admin_view(&state).await
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct PluginIdentity {
    pub plugin_id: i32,
    /// The name its user gave it.
    pub name: String,
    pub scopes: Vec<Scope>,
    /// The user it acts for.
    pub user_id: i32,
}

#[utoipa::path(
    get,
    path = "/me",
    tag = "plugins",
    summary = "The plugin a token belongs to",
    description = "Works with any plugin token, whatever its scopes, so it can be used to test one.",
    security(("plugin_token" = [])),
    responses(
        (status = 200, description = "Success", body = PluginIdentity),
        (status = 401, description = "Missing, unknown or revoked plugin token"),
        (status = 403, description = "Plugins are turned off"),
    ),
)]
pub async fn plugin_me(State(state): State<AppState>, headers: HeaderMap) -> AppResult<Json<PluginIdentity>> {
    let (caller, scopes) = plugins::identify(&state, &headers).await?;
    Ok(Json(PluginIdentity { plugin_id: caller.plugin_id, name: caller.name, scopes, user_id: caller.user_id }))
}
