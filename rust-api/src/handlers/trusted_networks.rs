// Admin: the private networks and host names the server may fetch feeds, audio and images from,
// and a checker that explains what the guard does with a URL.

use axum::{
    extract::{Path, State},
    http::HeaderMap,
    response::Json,
};
use serde::{Deserialize, Serialize};

use crate::{
    error::{AppError, AppResult},
    handlers::require_admin,
    services::trusted_networks::{self, AddError, Suggestion, TrustedNetwork},
    services::url_guard::{self, UrlReport},
    AppState,
};

#[derive(Serialize, utoipa::ToSchema)]
pub struct TrustedNetworks {
    pub entries: Vec<TrustedNetwork>,
}

#[utoipa::path(
    get,
    path = "/trusted_networks",
    tag = "settings",
    summary = "List trusted networks",
    description = "Admin only. Private networks and host names the server fetches feeds, audio and images from although they aren't public.",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = TrustedNetworks),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Not an admin"),
    ),
)]
pub async fn list_trusted_networks(State(state): State<AppState>, headers: HeaderMap) -> AppResult<Json<TrustedNetworks>> {
    require_admin(&state, &headers).await?;
    Ok(Json(TrustedNetworks { entries: trusted_networks::list(&state.db_pool).await? }))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct AddTrustedNetwork {
    /// A network ("192.168.1.0/24"), an address, a host name ("nas.lan"), a wildcard
    /// ("*.home.lan"), or a URL whose host is used.
    pub value: String,
    pub label: Option<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct AddTrustedNetworkResult {
    pub entry: Option<TrustedNetwork>,
    /// Why it wasn't added: empty, invalid, public, not_trustable, too_wide or exists.
    pub error: Option<String>,
}

#[utoipa::path(
    post,
    path = "/trusted_networks",
    tag = "settings",
    summary = "Trust a network or host name",
    description = "Admin only. Only non-public space can be trusted (public addresses are always allowed), and never link-local addresses such as cloud metadata services.",
    request_body = AddTrustedNetwork,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The stored entry, or why it wasn't added", body = AddTrustedNetworkResult),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Not an admin"),
    ),
)]
pub async fn add_trusted_network(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AddTrustedNetwork>,
) -> AppResult<Json<AddTrustedNetworkResult>> {
    require_admin(&state, &headers).await?;
    let error = match trusted_networks::add(&state.db_pool, &request.value, request.label.as_deref()).await {
        Ok(entry) => return Ok(Json(AddTrustedNetworkResult { entry: Some(entry), error: None })),
        Err(AddError::Db(e)) => return Err(e),
        Err(AddError::Exists) => "exists".to_string(),
        Err(AddError::Invalid(e)) => serde_json::to_value(e).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_else(|| "invalid".into()),
    };
    Ok(Json(AddTrustedNetworkResult { entry: None, error: Some(error) }))
}

#[utoipa::path(
    delete,
    path = "/trusted_networks/{id}",
    tag = "settings",
    summary = "Stop trusting a network or host name",
    params(("id" = i32, Path, description = "Entry ID")),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Removed", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Not an admin"),
        (status = 404, description = "No such entry"),
    ),
)]
pub async fn remove_trusted_network(State(state): State<AppState>, headers: HeaderMap, Path(id): Path<i32>) -> AppResult<Json<serde_json::Value>> {
    require_admin(&state, &headers).await?;
    if !trusted_networks::remove(&state.db_pool, id).await? {
        return Err(AppError::not_found("No such trusted network"));
    }
    Ok(Json(serde_json::json!({ "success": true })))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct CheckUrl {
    /// A feed or media URL, or a bare host name or address.
    pub url: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct CheckUrlResult {
    pub report: UrlReport,
    /// What could be trusted to allow it.
    pub suggestions: Vec<Suggestion>,
}

#[utoipa::path(
    post,
    path = "/trusted_networks/check",
    tag = "settings",
    summary = "Check whether the server may fetch a URL",
    description = "Admin only. Resolves the URL's host and says, for each address, whether the server would fetch from it and why. Nothing is fetched.",
    request_body = CheckUrl,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = CheckUrlResult),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Not an admin"),
    ),
)]
pub async fn check_trusted_url(State(state): State<AppState>, headers: HeaderMap, Json(request): Json<CheckUrl>) -> AppResult<Json<CheckUrlResult>> {
    require_admin(&state, &headers).await?;
    let report = url_guard::explain(&request.url).await;
    let suggestions = trusted_networks::suggestions(&report);
    Ok(Json(CheckUrlResult { report, suggestions }))
}
