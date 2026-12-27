//! What a plugin can ask about itself.

use axum::{extract::State, http::HeaderMap, response::Json};
use serde::Serialize;

use crate::{
    error::AppResult,
    services::plugins::{self, Scope},
    AppState,
};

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
