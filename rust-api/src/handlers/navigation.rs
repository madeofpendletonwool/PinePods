//! Which pages a user's web menu shows, in their order, and the page the top bar's shortcut opens.

use crate::error::{AppError, AppResult};
use crate::handlers::{extract_api_key, require_valid_api_key};
use crate::AppState;
use axum::{extract::State, http::HeaderMap, Json};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

const MAX_PAGES: usize = 60;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct MenuPage {
    /// The page's id, such as `feed` or `queue`.
    pub page: String,
    pub shown: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Navigation {
    /// Every page of the menu in order, hidden ones included. Empty for the default menu. The app
    /// adds pages that aren't listed.
    #[serde(default)]
    pub menu: Vec<MenuPage>,
    /// The page the top bar's shortcut opens. Left out, it's the queue.
    #[serde(default)]
    pub shortcut: Option<String>,
}

fn is_page_id(id: &str) -> bool {
    (1..=32).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
}

impl Navigation {
    fn check(&self) -> AppResult<()> {
        let mut seen = HashSet::new();
        if self.menu.len() > MAX_PAGES {
            return Err(AppError::bad_request("Too many pages."));
        }
        if !self.menu.iter().all(|p| is_page_id(&p.page) && seen.insert(p.page.as_str())) {
            return Err(AppError::bad_request("Each page needs a valid id and can only be listed once."));
        }
        if self.shortcut.as_deref().is_some_and(|id| !is_page_id(id)) {
            return Err(AppError::bad_request("The shortcut isn't a valid page id."));
        }
        Ok(())
    }
}

async fn caller(state: &AppState, headers: &HeaderMap) -> AppResult<i32> {
    let api_key = extract_api_key(headers)?;
    require_valid_api_key(state, &api_key).await?;
    state.db_pool.get_user_id_from_api_key(&api_key).await
}

#[utoipa::path(
    get,
    path = "/navigation",
    tag = "settings",
    summary = "Your web menu and top bar shortcut",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = Navigation),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_navigation(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Navigation>, AppError> {
    let user_id = caller(&state, &headers).await?;
    let saved = state.db_pool.get_navigation(user_id).await?;
    Ok(Json(saved.and_then(|json| serde_json::from_str(&json).ok()).unwrap_or_default()))
}

#[utoipa::path(
    put,
    path = "/navigation",
    tag = "settings",
    summary = "Change your web menu and top bar shortcut",
    description = "Replaces both. An empty object goes back to the defaults.",
    request_body = Navigation,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "What was stored", body = Navigation),
        (status = 400, description = "A page id is invalid or listed twice"),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn set_navigation(State(state): State<AppState>, headers: HeaderMap, Json(navigation): Json<Navigation>) -> Result<Json<Navigation>, AppError> {
    let user_id = caller(&state, &headers).await?;
    navigation.check()?;
    let json = serde_json::to_string(&navigation).map_err(|e| AppError::internal(e.to_string()))?;
    state.db_pool.set_navigation(user_id, &json).await?;
    Ok(Json(navigation))
}
