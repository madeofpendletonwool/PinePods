// Speakers and TVs (see `services::cast`): the admin's settings, and the links devices play from.

use std::sync::LazyLock;
use std::time::Duration;

use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{header, HeaderMap, Method, StatusCode},
    response::{Json, Response},
};
use serde::{Deserialize, Serialize};

use crate::{
    error::{AppError, AppResult},
    handlers::require_admin,
    services::{
        audio_only,
        cast::{self, db, driver::hash_key, source, AddError, BlockedDevice},
        trusted_networks::Suggestion,
        url_guard,
    },
    AppState,
};

#[derive(Serialize, utoipa::ToSchema)]
pub struct CastDevice {
    pub id: i32,
    /// `cast` (Chromecast) or `upnp`.
    pub kind: String,
    pub name: String,
    /// What the device calls itself.
    pub own_name: String,
    pub model: Option<String>,
    pub address: String,
    /// It has a screen.
    pub video: bool,
    /// Added by address.
    pub manual: bool,
    pub enabled: bool,
    /// It answers right now.
    pub online: bool,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct CastSettings {
    pub enabled: bool,
    /// The address devices are told to fetch episodes from; `null` works it out.
    pub server_url: Option<String>,
    /// The address worked out; `null` when it can't be, as in a container's own network.
    pub detected_url: Option<String>,
    /// Whether this server looks for devices by itself.
    pub searches: bool,
    pub devices: Vec<CastDevice>,
    /// Found on networks that aren't trusted, so they can't be used yet.
    pub blocked: Vec<BlockedDevice>,
    /// Who may play on the devices; admins always may.
    pub users: Vec<db::CastUser>,
}

async fn current(state: &AppState) -> AppResult<Json<CastSettings>> {
    let pool = &state.db_pool;
    let settings = db::settings(pool).await?;
    let devices = db::devices(pool).await?;
    let online = state.cast.online().await;
    let towards = match devices.first() {
        Some(d) => cast::device_ip(&d.address).await,
        None => None,
    };
    let config = state.cast.config();
    let towards = towards.unwrap_or_else(|| std::net::Ipv4Addr::new(192, 0, 2, 1).into());
    Ok(Json(CastSettings {
        enabled: settings.enabled,
        server_url: settings.server_url,
        detected_url: source::server_address(None, config.server_port, towards).await,
        searches: config.mdns.is_some() || config.ssdp.is_some(),
        devices: devices
            .into_iter()
            .map(|d| CastDevice {
                id: d.id,
                kind: d.kind.as_str().into(),
                name: d.name,
                own_name: d.own_name,
                model: d.model,
                address: d.address,
                video: d.video,
                manual: d.manual,
                online: d.enabled && online.contains(&d.id),
                enabled: d.enabled,
            })
            .collect(),
        blocked: if settings.enabled { state.cast.blocked() } else { Vec::new() },
        users: db::users(pool).await?,
    }))
}

#[utoipa::path(
    get,
    path = "/cast",
    tag = "settings",
    summary = "Get speakers and TVs",
    description = "Admin only. Chromecast and UPnP/DLNA devices, whether casting is on, and who may use it.",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = CastSettings),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Not an admin"),
    ),
)]
pub async fn get_cast(State(state): State<AppState>, headers: HeaderMap) -> AppResult<Json<CastSettings>> {
    require_admin(&state, &headers).await?;
    current(&state).await
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct UpdateCast {
    pub enabled: Option<bool>,
    /// An `http://` or `https://` address devices reach this server at; empty works it out.
    pub server_url: Option<String>,
}

#[utoipa::path(
    put,
    path = "/cast",
    tag = "settings",
    summary = "Change casting settings",
    description = "Admin only. Turning casting off stops what's playing on the devices.",
    request_body = UpdateCast,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The settings now", body = CastSettings),
        (status = 400, description = "Not a usable address"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Not an admin"),
    ),
)]
pub async fn update_cast(State(state): State<AppState>, headers: HeaderMap, Json(request): Json<UpdateCast>) -> AppResult<Json<CastSettings>> {
    require_admin(&state, &headers).await?;
    if let Some(url) = request.server_url.as_deref().map(str::trim) {
        if !url.is_empty() {
            let ok = url::Url::parse(url).is_ok_and(|u| {
                matches!(u.scheme(), "http" | "https") && u.host_str().is_some() && u.username().is_empty() && u.password().is_none() && u.query().is_none() && u.fragment().is_none()
            });
            if !ok || url.len() > 500 {
                return Err(AppError::bad_request("Enter an address such as http://192.168.1.10:8040"));
            }
        }
        db::set_server_url(&state.db_pool, (!url.is_empty()).then(|| url.trim_end_matches('/'))).await?;
    }
    if let Some(enabled) = request.enabled {
        db::set_enabled(&state.db_pool, enabled).await?;
    }
    state.cast.changed();
    current(&state).await
}

async fn require_on(state: &AppState) -> AppResult<()> {
    if db::settings(&state.db_pool).await?.enabled { Ok(()) } else { Err(AppError::bad_request("Casting is off")) }
}

#[utoipa::path(
    post,
    path = "/cast/search",
    tag = "settings",
    summary = "Search for speakers and TVs",
    description = "Admin only. Asks the server's network for devices; takes a few seconds.",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The settings with what was found", body = CastSettings),
        (status = 400, description = "Casting is off"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Not an admin"),
    ),
)]
pub async fn search_cast(State(state): State<AppState>, headers: HeaderMap) -> AppResult<Json<CastSettings>> {
    require_admin(&state, &headers).await?;
    require_on(&state).await?;
    cast::search(&state).await?;
    state.cast.changed();
    current(&state).await
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct AddCastDevice {
    /// A name or IP address, with a port if it isn't the usual one, or the address of a UPnP
    /// device description.
    pub address: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct AddCastDeviceResult {
    pub id: Option<i32>,
    /// Why it wasn't added: invalid, not_trusted or not_found.
    pub error: Option<String>,
    /// What to add to the trusted networks, for not_trusted.
    pub suggestions: Vec<Suggestion>,
}

#[utoipa::path(
    post,
    path = "/cast/devices",
    tag = "settings",
    summary = "Add a speaker or TV by address",
    description = "Admin only. For devices a search doesn't find, as from a container's own network.",
    request_body = AddCastDevice,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The device's ID, or why it wasn't added", body = AddCastDeviceResult),
        (status = 400, description = "Casting is off"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Not an admin"),
    ),
)]
pub async fn add_cast_device(State(state): State<AppState>, headers: HeaderMap, Json(request): Json<AddCastDevice>) -> AppResult<Json<AddCastDeviceResult>> {
    require_admin(&state, &headers).await?;
    require_on(&state).await?;
    let (error, suggestions) = match cast::add(&state, &request.address).await {
        Ok(device) => {
            state.cast.changed();
            return Ok(Json(AddCastDeviceResult { id: Some(device.id), error: None, suggestions: vec![] }));
        }
        Err(AddError::Db(e)) => return Err(e),
        Err(AddError::Invalid) => ("invalid", vec![]),
        Err(AddError::NotFound) => ("not_found", vec![]),
        Err(AddError::NotTrusted(s)) => ("not_trusted", s),
    };
    Ok(Json(AddCastDeviceResult { id: None, error: Some(error.into()), suggestions }))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct UpdateCastDevice {
    /// Empty goes back to the device's own name.
    pub name: Option<String>,
    pub enabled: Option<bool>,
}

#[utoipa::path(
    put,
    path = "/cast/devices/{id}",
    tag = "settings",
    summary = "Rename, turn on or turn off a speaker or TV",
    params(("id" = i32, Path, description = "Device ID")),
    request_body = UpdateCastDevice,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The settings now", body = CastSettings),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Not an admin"),
        (status = 404, description = "No such device"),
    ),
)]
pub async fn update_cast_device(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i32>,
    Json(request): Json<UpdateCastDevice>,
) -> AppResult<Json<CastSettings>> {
    require_admin(&state, &headers).await?;
    if !db::devices(&state.db_pool).await?.iter().any(|d| d.id == id) {
        return Err(AppError::not_found("No such device"));
    }
    if let Some(name) = &request.name {
        let name = cast::driver::clean_text(name, 100);
        db::rename_device(&state.db_pool, id, (!name.is_empty()).then_some(name.as_str())).await?;
    }
    if let Some(enabled) = request.enabled {
        db::set_device_enabled(&state.db_pool, id, enabled).await?;
    }
    state.cast.changed();
    current(&state).await
}

#[utoipa::path(
    delete,
    path = "/cast/devices/{id}",
    tag = "settings",
    summary = "Remove a speaker or TV",
    description = "Admin only. One that's still on the network comes back with the next search; turn it off to keep it away.",
    params(("id" = i32, Path, description = "Device ID")),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The settings now", body = CastSettings),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Not an admin"),
        (status = 404, description = "No such device"),
    ),
)]
pub async fn remove_cast_device(State(state): State<AppState>, headers: HeaderMap, Path(id): Path<i32>) -> AppResult<Json<CastSettings>> {
    require_admin(&state, &headers).await?;
    if !db::delete_device(&state.db_pool, id).await? {
        return Err(AppError::not_found("No such device"));
    }
    state.cast.changed();
    current(&state).await
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct UpdateCastUser {
    pub allowed: bool,
}

#[utoipa::path(
    put,
    path = "/cast/users/{user_id}",
    tag = "settings",
    summary = "Let a user play on speakers and TVs",
    params(("user_id" = i32, Path, description = "User ID")),
    request_body = UpdateCastUser,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The settings now", body = CastSettings),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Not an admin"),
    ),
)]
pub async fn update_cast_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(user_id): Path<i32>,
    Json(request): Json<UpdateCastUser>,
) -> AppResult<Json<CastSettings>> {
    require_admin(&state, &headers).await?;
    db::set_user_allowed(&state.db_pool, user_id, request.allowed).await?;
    state.cast.changed();
    current(&state).await
}

// ---------------------------------------------------------------------------------------------
// Links for devices
// ---------------------------------------------------------------------------------------------

/// A session not heard of for this long doesn't open its link any more.
const LINK_LIFE: i64 = 6 * 3600;

static MEDIA_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    url_guard::guarded_client()
        .user_agent(crate::services::http::PINEPODS_USER_AGENT)
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(60))
        .build()
        .expect("media client")
});

#[derive(Deserialize)]
pub struct MediaQuery {
    #[serde(default)]
    token: String,
}

#[utoipa::path(
    get,
    path = "/cast/media/{name}",
    tag = "episodes",
    summary = "Play an episode on a speaker or TV",
    description = "For the device itself. The key opens the one episode the device was asked to play, for as long as it plays it.",
    params(
        ("name" = String, Path, description = "Ignored; some devices go by the file ending"),
        ("token" = String, Query, description = "The link's key"),
    ),
    responses(
        (status = 200, description = "The audio or video"),
        (status = 206, description = "The requested part of it"),
        (status = 404, description = "The link isn't valid (any more)"),
    ),
)]
pub async fn cast_media(State(state): State<AppState>, Path(_name): Path<String>, Query(q): Query<MediaQuery>, method: Method, headers: HeaderMap) -> AppResult<Response> {
    let gone = || AppError::not_found("This link isn't valid any more");
    if q.token.len() != 64 {
        return Err(gone());
    }
    let hash = hash_key(&q.token);
    let session = db::session_by_token(&state.db_pool, &hash).await?.ok_or_else(gone)?;
    if chrono::Utc::now().timestamp() - session.updated_at > LINK_LIFE || !db::settings(&state.db_pool).await?.enabled {
        return Err(gone());
    }
    let item = source::resolve(&state, session.user_id, session.episode_id, session.is_youtube, !session.sound_only).await?.map_err(|_| gone())?;
    state.cast.note_fetch(&state, &hash).await;
    let mut response = match &item.origin {
        source::Origin::File(path) => {
            let sound;
            let path = if session.sound_only {
                sound = audio_only::sound_of(path).await?;
                &sound
            } else {
                path
            };
            super::media_stream::serve_episode_file(&path.to_string_lossy(), method, &headers).await?
        }
        source::Origin::Remote { url, login } => pass_on(url, login.as_ref(), item.content_type, method, &headers).await?,
    };
    let h = response.headers_mut();
    // The type it was announced with; a file's own guess goes by its name.
    if let (source::Origin::File(_), Ok(value)) = (&item.origin, item.content_type.parse()) {
        h.insert(header::CONTENT_TYPE, value);
    }
    h.insert(header::X_CONTENT_TYPE_OPTIONS, header::HeaderValue::from_static("nosniff"));
    h.insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
    h.insert("transferMode.dlna.org", header::HeaderValue::from_static("Streaming"));
    h.insert("contentFeatures.dlna.org", header::HeaderValue::from_static(cast::upnp::DLNA));
    Ok(response)
}

/// Fetch an episode for a device that can't, or mustn't, do it itself.
async fn pass_on(url: &str, login: Option<&(String, String)>, announced: &str, method: Method, headers: &HeaderMap) -> AppResult<Response> {
    let failed = |why: String| {
        tracing::warn!("Fetching an episode for a speaker failed: {why}");
        AppError::external_error("The episode couldn't be fetched")
    };
    url_guard::ensure_safe_public_url_async(url).await.map_err(failed)?;
    let ask = async |method: Method| {
        let mut request = MEDIA_CLIENT.request(method, url).header(header::ACCEPT_ENCODING, "identity");
        if let Some((user, password)) = login {
            request = request.basic_auth(user, Some(password));
        }
        for name in [header::RANGE, header::IF_RANGE] {
            if let Some(value) = headers.get(&name) {
                request = request.header(name, value);
            }
        }
        request.send().await.map_err(|e| failed(e.without_url().to_string()))
    };
    let usable = |status: StatusCode| matches!(status, StatusCode::OK | StatusCode::PARTIAL_CONTENT | StatusCode::RANGE_NOT_SATISFIABLE);
    let head = method == Method::HEAD;
    let mut upstream = ask(method).await?;
    if head && !usable(upstream.status()) {
        // Some hosts refuse to be asked about a file they do send.
        upstream = ask(Method::GET).await?;
    }
    let status = upstream.status();
    if !usable(status) {
        return Err(failed(format!("HTTP {status}")));
    }
    let kind = crate::services::http::content_type_of(&upstream);
    if kind.starts_with("text/") || kind.contains("html") || kind.contains("xml") {
        return Err(failed(format!("it's {}", cast::driver::clean_text(&kind, 60))));
    }
    let mut response = Response::builder().status(status);
    let known = ["audio/", "video/", "application/ogg"].iter().any(|k| kind.starts_with(k));
    let kind = if known { kind } else { announced.to_string() };
    response = response.header(header::CONTENT_TYPE, kind);
    for name in [header::CONTENT_LENGTH, header::CONTENT_RANGE, header::ACCEPT_RANGES, header::ETAG, header::LAST_MODIFIED] {
        if let Some(value) = upstream.headers().get(&name) {
            response = response.header(name, value);
        }
    }
    let body = if head { Body::empty() } else { Body::from_stream(upstream.bytes_stream()) };
    response.body(body).map_err(|e| failed(e.to_string()))
}
