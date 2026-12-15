//! Public demo mode endpoints (see `services::demo`).

use axum::{extract::State, http::HeaderMap, Json};
use serde::Serialize;

use super::extract_api_key;
use crate::{
    error::AppError,
    services::demo::{self, DemoSession},
    AppState,
};

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct DemoStatusResponse {
    /// Whether this server is a public demo.
    pub enabled: bool,
    /// How long a demo account lives, in minutes.
    pub session_minutes: i64,
}

/// Whether the login page should offer "Try the demo".
#[utoipa::path(
    get,
    path = "/demo_status",
    tag = "demo",
    summary = "Demo status",
    responses(
        (status = 200, description = "Success", body = DemoStatusResponse),
    ),
)]
pub async fn demo_status(State(state): State<AppState>) -> Json<DemoStatusResponse> {
    Json(DemoStatusResponse {
        enabled: state.config.demo.enabled,
        session_minutes: state.config.demo.session_minutes,
    })
}

/// Start a demo: create a throwaway account and sign the visitor in with its key.
#[utoipa::path(
    post,
    path = "/demo_session",
    tag = "demo",
    summary = "Start a demo session",
    responses(
        (status = 200, description = "A new demo account", body = DemoSession),
        (status = 404, description = "This server isn't a demo"),
        (status = 429, description = "Too many demos started from this address"),
        (status = 503, description = "The demo is full"),
    ),
)]
pub async fn start_demo_session(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<DemoSession>, AppError> {
    let client = demo::client_address(&headers);
    Ok(Json(demo::start_session(&state, client.as_deref()).await?))
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct DemoSessionInfo {
    /// When the caller's demo account is deleted, in seconds since 1970; null for a normal account.
    pub expires_at: Option<i64>,
}

/// When the caller's demo account ends.
#[utoipa::path(
    get,
    path = "/demo_session",
    tag = "demo",
    summary = "Get my demo session",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = DemoSessionInfo),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_demo_session(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<DemoSessionInfo>, AppError> {
    let api_key = extract_api_key(&headers)?;
    let user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let expires_at = if state.config.demo.enabled {
        demo::session_expires_at(&state, user_id).await?
    } else {
        None
    };
    Ok(Json(DemoSessionInfo { expires_at }))
}
