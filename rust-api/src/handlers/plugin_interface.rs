//! What plugins show in the apps. A plugin describes its settings and actions as data
//! (`/api/plugin/v1`, with its token); its user's apps draw them, change the settings and start
//! the actions (`/api/data/plugins`, with an API key). Admins see only that there is something.

use std::time::Duration;

use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Json, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{plugin_devices, plugins::signed_in, require_podcast_owner};
use crate::{
    error::{AppError, AppResult},
    services::{
        episode_aliases::current_ids,
        plugin_devices::{Outcome, Target},
        plugins::{
            self,
            describe::{Interface, Place, Status, Values},
            ui::{self, Changed, InvalidPluginSettings, PluginInterfaceView, PluginSettings},
            Scope,
        },
        rate_limit::RateLimiter,
    },
    AppState,
};

const MINUTE: Duration = Duration::from_secs(60);
/// Requests a plugin can make about its interface.
static PLUGIN_ASKS: RateLimiter<i32> = RateLimiter::new(60, MINUTE);
/// Actions a user can start, and times they can save settings.
static ACTIONS: RateLimiter<i32> = RateLimiter::new(30, MINUTE);
static CHANGES: RateLimiter<i32> = RateLimiter::new(60, MINUTE);

fn allow(limiter: &RateLimiter<i32>, id: i32) -> AppResult<()> {
    limiter.allow(id).then_some(()).ok_or_else(|| AppError::too_many_requests("Wait a minute and try again"))
}

// ---- the plugin ----

async fn plugin(state: &AppState, headers: &HeaderMap) -> AppResult<plugins::PluginCaller> {
    let caller = plugins::authorize(state, headers, Scope::Interface).await?;
    allow(&PLUGIN_ASKS, caller.plugin_id)?;
    Ok(caller)
}

#[utoipa::path(
    put,
    path = "/interface",
    tag = "plugins",
    summary = "Describe the plugin's settings and actions",
    description = "Replaces the whole description, which the user's apps draw. It's kept until the next one. At most 32 KB, 30 settings, 20 actions and 50 options each. Values the user entered stay for settings that are still there with the same type, if they still fit; the others are dropped. Needs the `interface` scope.",
    request_body = Interface,
    security(("plugin_token" = [])),
    responses(
        (status = 200, description = "The description as it was stored, with its texts cleaned", body = Interface),
        (status = 400, description = "Something in it isn't allowed; `message` names the field"),
        (status = 401, description = "Invalid or missing plugin token"),
        (status = 403, description = "The token doesn't have the scope"),
        (status = 429, description = "More than 60 requests in a minute"),
    ),
)]
pub async fn put_plugin_interface(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> AppResult<Json<Interface>> {
    let caller = plugin(&state, &headers).await?;
    Ok(Json(ui::describe(&state, &caller, Interface::parse(&body)?).await?))
}

#[utoipa::path(
    put,
    path = "/status",
    tag = "plugins",
    summary = "Say how the plugin is doing",
    description = "One line shown with the plugin, at most 300 characters. It's kept until the next one. Needs the `interface` scope.",
    request_body = Status,
    security(("plugin_token" = [])),
    responses(
        (status = 200, description = "The status as it was stored", body = Status),
        (status = 400, description = "Unknown state, or too long; `message` names the field"),
        (status = 401, description = "Invalid or missing plugin token"),
        (status = 403, description = "The token doesn't have the scope"),
        (status = 429, description = "More than 60 requests in a minute"),
    ),
)]
pub async fn put_plugin_status(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> AppResult<Json<Status>> {
    let caller = plugin(&state, &headers).await?;
    let status = Status::parse(&body)?;
    ui::report_status(&state, &caller, &status).await?;
    Ok(Json(status))
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct PluginSettingValues {
    /// By key. What the user hasn't set has its default, or `null`.
    #[schema(value_type = std::collections::HashMap<String, Value>)]
    pub values: Values,
}

#[utoipa::path(
    get,
    path = "/settings",
    tag = "plugins",
    summary = "The plugin's settings as its user entered them",
    description = "Secrets included. Ask when the plugin starts and when its socket says `settings_changed`. Needs the `interface` scope.",
    security(("plugin_token" = [])),
    responses(
        (status = 200, description = "Every setting of the description", body = PluginSettingValues),
        (status = 401, description = "Invalid or missing plugin token"),
        (status = 403, description = "The token doesn't have the scope"),
        (status = 429, description = "More than 60 requests in a minute"),
    ),
)]
pub async fn get_plugin_setting_values(State(state): State<AppState>, headers: HeaderMap) -> AppResult<Response> {
    let caller = plugin(&state, &headers).await?;
    let values = ui::values(&state, &caller).await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(PluginSettingValues { values })).into_response())
}

// ---- its user ----

fn not_found() -> AppError {
    AppError::not_found("Plugin not found")
}

/// The user, while plugins are on: otherwise nobody has any.
async fn user(state: &AppState, headers: &HeaderMap) -> AppResult<i32> {
    let user_id = signed_in(state, headers).await?;
    if !plugins::enabled(state).await? {
        return Err(not_found());
    }
    Ok(user_id)
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct PluginInterfaces {
    pub plugins: Vec<PluginInterfaceView>,
}

#[utoipa::path(
    get,
    path = "/plugins/interfaces",
    tag = "plugins",
    summary = "What your plugins show in the apps",
    description = "Only plugins that described something. Empty while plugins are turned off.",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = PluginInterfaces),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn list_plugin_interfaces(State(state): State<AppState>, headers: HeaderMap) -> AppResult<Json<PluginInterfaces>> {
    let user_id = signed_in(&state, &headers).await?;
    let on = plugins::enabled(&state).await?;
    Ok(Json(PluginInterfaces { plugins: if on { ui::interfaces(&state, user_id).await? } else { Vec::new() } }))
}

#[utoipa::path(
    get,
    path = "/plugins/{plugin_id}/settings",
    tag = "plugins",
    summary = "A plugin's settings",
    description = "Only for its owner. A secret is never returned, only whether it's set.",
    params(("plugin_id" = i32, Path, description = "Plugin ID")),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = PluginSettings),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "You have no such plugin"),
    ),
)]
pub async fn get_plugin_settings(State(state): State<AppState>, headers: HeaderMap, Path(plugin_id): Path<i32>) -> AppResult<Json<PluginSettings>> {
    let user_id = user(&state, &headers).await?;
    Ok(Json(ui::settings(&state, user_id, plugin_id).await?.ok_or_else(not_found)?))
}

/// New values, by key. Settings that aren't mentioned stay as they are; `null` clears one.
#[derive(Deserialize, utoipa::ToSchema)]
pub struct ChangePluginSettings {
    pub values: serde_json::Map<String, Value>,
}

#[utoipa::path(
    put,
    path = "/plugins/{plugin_id}/settings",
    tag = "plugins",
    summary = "Change a plugin's settings",
    description = "Only for its owner. The plugin is told to fetch them again.",
    params(("plugin_id" = i32, Path, description = "Plugin ID")),
    request_body = ChangePluginSettings,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Saved", body = PluginSettings),
        (status = 400, description = "Nothing was saved; `fields` says what's wrong with which setting", body = InvalidPluginSettings),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "You have no such plugin"),
        (status = 429, description = "Too many changes in a minute"),
    ),
)]
pub async fn update_plugin_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(plugin_id): Path<i32>,
    Json(request): Json<Value>,
) -> AppResult<Response> {
    let user_id = user(&state, &headers).await?;
    allow(&CHANGES, user_id)?;
    // Read here, because the framework's own error would repeat what was sent.
    let changes = request["values"].as_object().ok_or_else(|| AppError::bad_request("values: must be an object"))?;
    match ui::change(&state, user_id, plugin_id, changes).await?.ok_or_else(not_found)? {
        Changed::Saved(settings, changed) => {
            if changed {
                plugin_devices::settings_changed(&state, plugin_id).await;
            }
            Ok(Json(settings).into_response())
        }
        Changed::Invalid(fields) => {
            Ok((StatusCode::BAD_REQUEST, Json(InvalidPluginSettings { error: "invalid_settings".into(), fields })).into_response())
        }
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct RunPluginAction {
    pub target: Target,
}

#[derive(Debug, Clone, Copy, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PluginActionFailure {
    /// The plugin isn't connected.
    Offline,
    /// It didn't answer within 20 seconds, and may still do it.
    Timeout,
    /// The plugin says it couldn't.
    Refused,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct PluginActionResult {
    pub ok: bool,
    /// From the plugin, for the user.
    pub message: Option<String>,
    /// Only when it isn't `ok`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<PluginActionFailure>,
}

impl From<Outcome> for PluginActionResult {
    fn from(outcome: Outcome) -> Self {
        let (ok, message, reason) = match outcome {
            Outcome::Answered { ok: true, message } => (true, message, None),
            Outcome::Answered { ok: false, message } => (false, message, Some(PluginActionFailure::Refused)),
            Outcome::Offline => (false, None, Some(PluginActionFailure::Offline)),
            Outcome::Timeout => (false, None, Some(PluginActionFailure::Timeout)),
        };
        Self { ok, message, reason }
    }
}

/// The target as the plugin gets it, if the user has it.
async fn own_target(state: &AppState, user_id: i32, target: Target) -> AppResult<Target> {
    Ok(match target {
        Target::Episode { mut episode_id, is_youtube } => {
            let db = &state.db_pool;
            if !is_youtube {
                episode_id = current_ids(&state.merged_episodes, db, &[episode_id]).await?.get(&episode_id).copied().unwrap_or(episode_id);
            }
            if !db.episode_belongs_to_user(episode_id, user_id, is_youtube).await? {
                return Err(AppError::not_found("Episode not found"));
            }
            Target::Episode { episode_id, is_youtube }
        }
        Target::Podcast { podcast_id } => {
            require_podcast_owner(state, user_id, podcast_id).await?;
            target
        }
        Target::Settings => target,
    })
}

#[utoipa::path(
    post,
    path = "/plugins/{plugin_id}/actions/{action}",
    tag = "plugins",
    summary = "Have a plugin do something",
    description = "Only for its owner. Waits up to 20 seconds for the plugin's answer. When it couldn't, that's a 200 as well, with `ok: false` and a `reason`.",
    params(
        ("plugin_id" = i32, Path, description = "Plugin ID"),
        ("action" = String, Path, description = "The action's ID"),
    ),
    request_body = RunPluginAction,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "What came of it", body = PluginActionResult),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "You have no such plugin, episode or podcast, or the action isn't offered there"),
        (status = 422, description = "Unknown kind of target"),
        (status = 429, description = "More than 30 actions in a minute"),
    ),
)]
pub async fn run_plugin_action(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((plugin_id, action)): Path<(i32, String)>,
    Json(request): Json<RunPluginAction>,
) -> AppResult<Json<PluginActionResult>> {
    let user_id = user(&state, &headers).await?;
    let place = match request.target {
        Target::Episode { .. } => Place::Episode,
        Target::Podcast { .. } => Place::Podcast,
        Target::Settings => Place::Settings,
    };
    let offered = ui::action(&state, user_id, plugin_id, &action).await?.filter(|a| a.places.contains(&place));
    let offered = offered.ok_or_else(not_found)?;
    allow(&ACTIONS, user_id)?;
    let target = own_target(&state, user_id, request.target).await?;
    Ok(Json(plugin_devices::act(&state, plugin_id, &offered.id, target).await.into()))
}
