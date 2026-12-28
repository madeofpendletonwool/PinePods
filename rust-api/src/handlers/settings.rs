use axum::{
    extract::{Path, Query, State, Multipart, Json},
    http::HeaderMap,
};
use serde::{Deserialize, Serialize};

use crate::{
    error::AppError,
    handlers::{extract_api_key, require_valid_api_key, check_user_access},
    models::{AvailableLanguage, LanguageUpdateRequest, UserLanguageResponse, AvailableLanguagesResponse},
    services::auto_queue_filter::AutoQueueFilter,
    services::sync::engine::{self, RunMode},
    services::sync::targets::gpodder::GpodderTarget,
    AppState,
};
use tracing::{debug, error, info, warn};
use crate::database::dialect::dialect_match;
use crate::services::media::MediaRef;

// Request struct for set_theme
#[derive(Deserialize, utoipa::ToSchema)]
pub struct SetThemeRequest {
    pub user_id: i32,
    pub new_theme: String,
}

// Request struct for set_playback_speed - matches Python SetPlaybackSpeedUser model exactly
#[derive(Deserialize, utoipa::ToSchema)]
pub struct SetPlaybackSpeedUser {
    pub user_id: i32,
    pub playback_speed: f64,
}

// Set user theme - matches Python api_set_theme function exactly
#[utoipa::path(
    put,
    path = "/user/set_theme",
    tag = "settings",
    summary = "Set theme",
    request_body = SetThemeRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn set_theme(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SetThemeRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or user can only set their own theme
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only set your own theme!"));
    }

    state.db_pool.set_theme(request.user_id, &request.new_theme).await?;

    Ok(Json(serde_json::json!({ "message": "Theme updated successfully" })))
}

/// Choose whether the theme follows the device's light/dark mode, and the theme for each.
/// Never touches the fixed theme set by `/user/set_theme`.
#[utoipa::path(
    put,
    path = "/user/theme_settings",
    tag = "settings",
    summary = "Update match-system theme settings",
    request_body = crate::models::UpdateThemeSettingsRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The settings after the change", body = crate::models::ThemeSettings),
        (status = 400, description = "A theme name is empty or too long"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Another user's settings"),
    ),
)]
pub async fn update_theme_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<crate::models::UpdateThemeSettingsRequest>,
) -> Result<Json<crate::models::ThemeSettings>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only set your own theme!"));
    }

    for name in [&request.light_theme, &request.dark_theme].into_iter().flatten() {
        if name.trim().is_empty() || name.chars().count() > 255 {
            return Err(AppError::bad_request("Theme names must be 1 to 255 characters"));
        }
    }

    state.db_pool.update_theme_settings(&request).await?;
    Ok(Json(state.db_pool.get_theme_settings(request.user_id).await?))
}

// Set user playback speed - matches Python api_set_playback_speed_user function exactly
#[utoipa::path(
    post,
    path = "/user/set_playback_speed",
    tag = "settings",
    summary = "Set playback speed user",
    request_body = SetPlaybackSpeedUser,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn set_playback_speed_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SetPlaybackSpeedUser>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or user can only set their own playback speed
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only modify your own settings."));
    }

    state.db_pool.set_playback_speed_user(request.user_id, request.playback_speed).await?;

    Ok(Json(serde_json::json!({ "detail": "Default playback speed updated." })))
}

// Request struct for set_default_volume_user (#828)
#[derive(Deserialize, utoipa::ToSchema)]
pub struct SetDefaultVolumeUser {
    pub user_id: i32,
    pub volume: i32,
}

// Set per-user default playback volume (0-100) (#828) - mirrors set_playback_speed_user
#[utoipa::path(
    post,
    path = "/user/set_default_volume",
    tag = "settings",
    summary = "Set default volume (user default)",
    request_body = SetDefaultVolumeUser,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn set_default_volume_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SetDefaultVolumeUser>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or user can only set their own default volume
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only modify your own settings."));
    }

    let volume = request.volume.clamp(0, 100);
    state.db_pool.set_default_volume(request.user_id, volume).await?;

    Ok(Json(serde_json::json!({ "detail": "Default volume updated." })))
}

// Request struct for set_auto_download_delete_days_user (#655)
#[derive(Deserialize, utoipa::ToSchema)]
pub struct SetAutoDownloadDeleteDaysUser {
    pub user_id: i32,
    pub days: i32,
}

// Set per-user default server-download retention window (#655)
#[utoipa::path(
    post,
    path = "/user/set_auto_download_delete_days",
    tag = "settings",
    summary = "Set auto-delete downloads days (user default)",
    request_body = SetAutoDownloadDeleteDaysUser,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn set_auto_download_delete_days_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SetAutoDownloadDeleteDaysUser>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or user can only modify their own settings
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only modify your own settings."));
    }

    let days = request.days.max(0);
    state.db_pool.set_auto_download_delete_days_user(request.user_id, days).await?;

    Ok(Json(serde_json::json!({ "detail": "Default auto-delete downloads setting updated." })))
}

// User info response struct
#[derive(Serialize, utoipa::ToSchema)]
pub struct UserInfo {
    pub userid: i32,
    pub fullname: String,
    pub username: String,
    pub email: String,
    #[serde(serialize_with = "bool_to_int")]
    pub isadmin: bool,
}

// Helper function to serialize boolean as integer for Python compatibility
fn bool_to_int<S>(value: &bool, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    serializer.serialize_i32(if *value { 1 } else { 0 })
}

// Get all users info - matches Python api_get_user_info function exactly (admin only)
#[utoipa::path(
    get,
    path = "/get_user_info",
    tag = "settings",
    summary = "Get user info",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = Vec<UserInfo>),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_user_info(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<UserInfo>>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check if user is admin (matches Python check_if_admin dependency)
    let user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_admin = state.db_pool.user_admin_check(user_id).await?;
    
    if !is_admin {
        return Err(AppError::forbidden("Admin access required"));
    }

    let user_info = state.db_pool.get_user_info().await?;
    Ok(Json(user_info))
}

// Get specific user info - matches Python api_get_my_user_info function exactly
#[utoipa::path(
    get,
    path = "/my_user_info/{user_id}",
    tag = "settings",
    summary = "Get my user info",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_my_user_info(
    State(state): State<AppState>,
    Path(user_id): Path<i32>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or user can only get their own info
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != user_id && !is_web_key {
        return Err(AppError::forbidden("You can only retrieve your own user information!"));
    }

    let user_info = state.db_pool.get_my_user_info(user_id).await?;
    match user_info {
        Some(info) => Ok(Json(info)),
        None => Err(AppError::not_found("User not found")),
    }
}

// Request struct for add_user
#[derive(Deserialize, utoipa::ToSchema)]
pub struct AddUserRequest {
    pub fullname: String,
    pub username: String,
    pub email: String,
    pub hash_pw: String,
}

// Add user - matches Python api_add_user function exactly (admin only)
#[utoipa::path(
    post,
    path = "/add_user",
    tag = "settings",
    summary = "Add user",
    request_body = AddUserRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn add_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(user_values): Json<AddUserRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check if user is admin (matches Python check_if_admin dependency)
    let requesting_user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_admin = state.db_pool.user_admin_check(requesting_user_id).await?;
    
    if !is_admin {
        return Err(AppError::forbidden("Admin access required"));
    }

    match state.db_pool.add_user(&user_values.fullname, &user_values.username.to_lowercase(), &user_values.email, &user_values.hash_pw).await {
        Ok(user_id) => Ok(Json(serde_json::json!({ "detail": "Success", "user_id": user_id }))),
        Err(e) => {
            let error_msg = format!("{}", e);
            if error_msg.contains("username") && error_msg.contains("duplicate") {
                Err(AppError::Conflict("This username is already taken. Please choose a different username.".to_string()))
            } else if error_msg.contains("email") && error_msg.contains("duplicate") {
                Err(AppError::Conflict("This email is already in use. Please use a different email address.".to_string()))
            } else {
                Err(AppError::internal("Failed to create user"))
            }
        }
    }
}

// Add login user - matches Python api_add_user (add_login_user endpoint) function exactly (self-service)
#[utoipa::path(
    post,
    path = "/add_login_user",
    tag = "settings",
    summary = "Add login user",
    request_body = AddUserRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn add_login_user(
    State(state): State<AppState>,
    Json(user_values): Json<AddUserRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    // Check if self-service user registration is enabled (matches Python check_self_service)
    let self_service_status = state.db_pool.self_service_status().await?;
    
    if !self_service_status.status {
        return Err(AppError::forbidden("Your API key is either invalid or does not have correct permission"));
    }

    match state.db_pool.add_user(&user_values.fullname, &user_values.username.to_lowercase(), &user_values.email, &user_values.hash_pw).await {
        Ok(user_id) => Ok(Json(serde_json::json!({ "detail": "User added successfully", "user_id": user_id }))),
        Err(e) => {
            let error_msg = format!("{}", e);
            if error_msg.contains("username") && error_msg.contains("duplicate") {
                Err(AppError::Conflict("This username is already taken. Please choose a different username.".to_string()))
            } else if error_msg.contains("email") && error_msg.contains("duplicate") {
                Err(AppError::Conflict("This email address is already registered. Please use a different email.".to_string()))
            } else {
                Err(AppError::internal("An unexpected error occurred while creating the user"))
            }
        }
    }
}

// Set fullname - matches Python api_set_fullname function exactly
#[utoipa::path(
    put,
    path = "/set_fullname/{user_id}",
    tag = "settings",
    summary = "Set fullname",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn set_fullname(
    State(state): State<AppState>,
    Path(user_id): Path<i32>,
    Query(params): Query<std::collections::HashMap<String, String>>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let new_name = params.get("new_name")
        .ok_or_else(|| AppError::bad_request("Missing new_name parameter"))?;

    // Check authorization - admins can edit other users, users can edit themselves
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_admin = state.db_pool.user_admin_check(user_id_from_api_key).await?;

    if user_id != user_id_from_api_key && !is_admin {
        return Err(AppError::forbidden("You can only update your own full name"));
    }

    state.db_pool.set_fullname(user_id, new_name).await?;
    Ok(Json(serde_json::json!({ "detail": "Fullname updated." })))
}

// Request struct for set_password
#[derive(Deserialize, utoipa::ToSchema)]
pub struct PasswordUpdateRequest {
    pub hash_pw: String,
}

// Set password - matches Python api_set_password function exactly
#[utoipa::path(
    put,
    path = "/set_password/{user_id}",
    tag = "settings",
    summary = "Set password",
    params(("user_id" = i32, Path)),
    request_body = PasswordUpdateRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn set_password(
    State(state): State<AppState>,
    Path(user_id): Path<i32>,
    headers: HeaderMap,
    Json(request): Json<PasswordUpdateRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - admins can edit other users, users can edit themselves
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_admin = state.db_pool.user_admin_check(user_id_from_api_key).await?;

    if user_id != user_id_from_api_key && !is_admin {
        return Err(AppError::forbidden("You can only update your own password"));
    }

    state.db_pool.set_password(user_id, &request.hash_pw).await?;
    Ok(Json(serde_json::json!({ "detail": "Password updated." })))
}

// Delete user - matches Python api_delete_user function exactly (admin only)
#[utoipa::path(
    delete,
    path = "/user/delete/{user_id}",
    tag = "settings",
    summary = "Delete user",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn delete_user(
    State(state): State<AppState>,
    Path(user_id): Path<i32>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check if user is admin (matches Python check_if_admin dependency)
    let requesting_user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_admin = state.db_pool.user_admin_check(requesting_user_id).await?;
    
    if !is_admin {
        return Err(AppError::forbidden("Admin access required"));
    }

    if user_id == 1 {
        return Err(AppError::forbidden("The background tasks user cannot be deleted"));
    }
    if state.db_pool.final_admin(user_id).await? {
        return Err(AppError::forbidden("Cannot delete the last admin"));
    }

    state.db_pool.delete_user(user_id).await?;
    crate::services::plugins::recheck(&state).await;
    Ok(Json(serde_json::json!({ "status": "User deleted" })))
}

// Request struct for set_email
#[derive(Deserialize, utoipa::ToSchema)]
pub struct SetEmailRequest {
    pub user_id: i32,
    pub new_email: String,
}

// Set email - matches Python api_set_email function exactly
#[utoipa::path(
    put,
    path = "/user/set_email",
    tag = "settings",
    summary = "Set email",
    request_body = SetEmailRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn set_email(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SetEmailRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - admins can edit other users, users can edit themselves
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_admin = state.db_pool.user_admin_check(user_id_from_api_key).await?;

    if request.user_id != user_id_from_api_key && !is_admin {
        return Err(AppError::forbidden("You can only update your own email"));
    }

    state.db_pool.set_email(request.user_id, &request.new_email).await?;
    Ok(Json(serde_json::json!({ "detail": "Email updated." })))
}

// Request struct for set_username  
#[derive(Deserialize, utoipa::ToSchema)]
pub struct SetUsernameRequest {
    pub user_id: i32,
    pub new_username: String,
}

// Set username - matches Python api_set_username function exactly
#[utoipa::path(
    put,
    path = "/user/set_username",
    tag = "settings",
    summary = "Set username",
    request_body = SetUsernameRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn set_username(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SetUsernameRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - admins can edit other users, users can edit themselves
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_admin = state.db_pool.user_admin_check(user_id_from_api_key).await?;

    if request.user_id != user_id_from_api_key && !is_admin {
        return Err(AppError::forbidden("You can only update your own username"));
    }

    state.db_pool.set_username(request.user_id, &request.new_username.to_lowercase()).await?;
    Ok(Json(serde_json::json!({ "detail": "Username updated." })))
}

// Request struct for set_isadmin
#[derive(Deserialize, utoipa::ToSchema)]
pub struct SetIsAdminRequest {
    pub user_id: i32,
    pub isadmin: bool,
}

// Set isadmin - matches Python api_set_isadmin function exactly (admin only)
#[utoipa::path(
    put,
    path = "/user/set_isadmin",
    tag = "settings",
    summary = "Set isadmin",
    request_body = SetIsAdminRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn set_isadmin(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SetIsAdminRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check if user is admin (matches Python check_if_admin dependency)
    let requesting_user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_admin = state.db_pool.user_admin_check(requesting_user_id).await?;
    
    if !is_admin {
        return Err(AppError::forbidden("Admin access required"));
    }

    if !request.isadmin && state.db_pool.final_admin(request.user_id).await? {
        return Err(AppError::forbidden("Cannot remove admin rights from the last admin"));
    }

    state.db_pool.set_isadmin(request.user_id, request.isadmin).await?;
    Ok(Json(serde_json::json!({ "detail": "IsAdmin status updated." })))
}

// Final admin check - matches Python api_final_admin function exactly (admin only)
#[utoipa::path(
    get,
    path = "/user/final_admin/{user_id}",
    tag = "settings",
    summary = "Final admin",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn final_admin(
    State(state): State<AppState>,
    Path(user_id): Path<i32>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check if user is admin (matches Python check_if_admin dependency)
    let requesting_user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_admin = state.db_pool.user_admin_check(requesting_user_id).await?;
    
    if !is_admin {
        return Err(AppError::forbidden("Admin access required"));
    }

    let is_final_admin = state.db_pool.final_admin(user_id).await?;
    Ok(Json(serde_json::json!({ "final_admin": is_final_admin })))
}

// Enable/disable downloads - matches Python api_enable_disable_downloads function exactly (admin only)
#[utoipa::path(
    post,
    path = "/enable_disable_downloads",
    tag = "settings",
    summary = "Enable disable downloads",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn enable_disable_downloads(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check if user is admin (matches Python check_if_admin dependency)
    let requesting_user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_admin = state.db_pool.user_admin_check(requesting_user_id).await?;
    
    if !is_admin {
        return Err(AppError::forbidden("Admin access required"));
    }

    state.db_pool.enable_disable_downloads().await?;
    Ok(Json(serde_json::json!({ "success": true })))
}

// Enable/disable self service - matches Python api_enable_disable_self_service function exactly (admin only)
#[utoipa::path(
    post,
    path = "/enable_disable_self_service",
    tag = "settings",
    summary = "Enable disable self service",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn enable_disable_self_service(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check if user is admin (matches Python check_if_admin dependency)
    let requesting_user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_admin = state.db_pool.user_admin_check(requesting_user_id).await?;
    
    if !is_admin {
        return Err(AppError::forbidden("Admin access required"));
    }

    state.db_pool.enable_disable_self_service().await?;
    Ok(Json(serde_json::json!({ "success": true })))
}

// Get RSS feed status - matches Python get_rss_feed_status function exactly
#[utoipa::path(
    get,
    path = "/rss_feed_status",
    tag = "settings",
    summary = "Rss feed status",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = bool),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn rss_feed_status(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<bool>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let result = state.db_pool.get_rss_feed_status(user_id).await?;
    Ok(Json(result))
}

// Toggle RSS feeds - matches Python toggle_rss_feeds function exactly
#[utoipa::path(
    post,
    path = "/toggle_rss_feeds",
    tag = "settings",
    summary = "Toggle rss feeds",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn toggle_rss_feeds(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let new_status = state.db_pool.toggle_rss_feeds(user_id).await?;
    Ok(Json(serde_json::json!({ "success": true, "enabled": new_status })))
}

// Get download status - matches Python api_download_status function exactly
#[utoipa::path(
    get,
    path = "/download_status",
    tag = "settings",
    summary = "Download status",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = bool),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn download_status(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<bool>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let result = state.downloads_enabled().await?;
    Ok(Json(result))
}

// Admin download-metadata settings payload (#451/#533/#658). Used for both the
// GET response and the POST request body.
#[derive(Serialize, Deserialize, utoipa::ToSchema)]
pub struct DownloadMetadataSettings {
    pub folder_cover: bool,
    pub episode_cover: bool,
    pub metadata_sidecar: bool,
    pub metadata_format: String,
    pub metadata_subfolder: bool,
}

impl From<crate::services::download_metadata::DownloadSettings> for DownloadMetadataSettings {
    fn from(s: crate::services::download_metadata::DownloadSettings) -> Self {
        Self {
            folder_cover: s.folder_cover,
            episode_cover: s.episode_cover,
            metadata_sidecar: s.metadata_sidecar,
            metadata_format: s.metadata_format,
            metadata_subfolder: s.metadata_subfolder,
        }
    }
}

impl From<DownloadMetadataSettings> for crate::services::download_metadata::DownloadSettings {
    fn from(s: DownloadMetadataSettings) -> Self {
        Self {
            folder_cover: s.folder_cover,
            episode_cover: s.episode_cover,
            metadata_sidecar: s.metadata_sidecar,
            metadata_format: s.metadata_format,
            metadata_subfolder: s.metadata_subfolder,
        }
    }
}

// Get the admin download-metadata settings (#451/#533/#658).
#[utoipa::path(
    get,
    path = "/download_metadata_settings",
    tag = "settings",
    summary = "Get download metadata settings",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = DownloadMetadataSettings),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_download_metadata_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<DownloadMetadataSettings>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let settings = state.db_pool.get_download_settings().await?;
    Ok(Json(settings.into()))
}

// Update the admin download-metadata settings (#451/#533/#658). Admin only.
#[utoipa::path(
    post,
    path = "/download_metadata_settings",
    tag = "settings",
    summary = "Set download metadata settings",
    request_body = DownloadMetadataSettings,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn set_download_metadata_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<DownloadMetadataSettings>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let requesting_user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_admin = state.db_pool.user_admin_check(requesting_user_id).await?;
    if !is_admin {
        return Err(AppError::forbidden("Admin access required"));
    }

    state.db_pool.set_download_settings(&payload.into()).await?;
    Ok(Json(serde_json::json!({ "success": true })))
}

// Get self service status - matches Python api_self_service_status function exactly
#[utoipa::path(
    get,
    path = "/admin_self_service_status",
    tag = "settings",
    summary = "Self service status",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn self_service_status(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let result = state.db_pool.self_service_status().await?;
    Ok(Json(serde_json::json!({
        "status": result.status,
        "first_admin_created": result.admin_exists
    })))
}

// Request struct for save_email_settings
#[derive(Deserialize, utoipa::ToSchema)]
pub struct SaveEmailSettingsRequest {
    pub email_settings: EmailSettings,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct EmailSettings {
    pub server_name: String,
    // Clients send the port as a string and the flag as a bool; document the wire format.
    #[serde(deserialize_with = "deserialize_string_to_i32")]
    #[schema(value_type = String, example = "587")]
    pub server_port: i32,
    pub from_email: String,
    pub send_mode: String,
    pub encryption: String,
    #[serde(deserialize_with = "deserialize_bool_to_i32")]
    #[schema(value_type = bool)]
    pub auth_required: i32,
    pub email_username: String,
    pub email_password: String,
}

// Helper function to deserialize string to i32
fn deserialize_string_to_i32<'de, D>(deserializer: D) -> Result<i32, D::Error>
where 
    D: serde::Deserializer<'de>
{
    use serde::de::Error;
    
    let s = String::deserialize(deserializer)?;
    s.parse::<i32>().map_err(D::Error::custom)
}

// Helper function to deserialize bool to i32
fn deserialize_bool_to_i32<'de, D>(deserializer: D) -> Result<i32, D::Error>
where 
    D: serde::Deserializer<'de>
{
    let b = bool::deserialize(deserializer)?;
    Ok(if b { 1 } else { 0 })
}

// Save email settings - matches Python api_save_email_settings function exactly (admin only)
#[utoipa::path(
    post,
    path = "/save_email_settings",
    tag = "settings",
    summary = "Save email settings",
    request_body = SaveEmailSettingsRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn save_email_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SaveEmailSettingsRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check if user is admin (matches Python check_if_admin dependency)
    let requesting_user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_admin = state.db_pool.user_admin_check(requesting_user_id).await?;
    
    if !is_admin {
        return Err(AppError::forbidden("Admin access required"));
    }

    // The settings page never receives the stored password, so a blank one means "keep it".
    let mut settings = request.email_settings;
    if settings.email_password.is_empty() && settings.auth_required != 0 {
        if let Some(current) = state.db_pool.get_email_settings().await? {
            settings.email_password = current.password;
        }
    }
    state.db_pool.save_email_settings(&settings).await?;
    Ok(Json(serde_json::json!({ "detail": "Email settings saved." })))
}

// Email settings response struct
#[derive(Serialize, utoipa::ToSchema)]
pub struct EmailSettingsResponse {
    #[serde(rename = "Emailsettingsid")]
    pub emailsettingsid: i32,
    #[serde(rename = "ServerName")]
    pub server_name: String,
    #[serde(rename = "ServerPort")]
    pub server_port: i32,
    #[serde(rename = "FromEmail")]
    pub from_email: String,
    #[serde(rename = "SendMode")]
    pub send_mode: String,
    #[serde(rename = "Encryption")]
    pub encryption: String,
    #[serde(rename = "AuthRequired")]
    pub auth_required: i32,
    #[serde(rename = "Username")]
    pub username: String,
    #[serde(rename = "Password")]
    pub password: String,
}

// Get email settings - matches Python api_get_email_settings function exactly (admin only)
#[utoipa::path(
    get,
    path = "/get_email_settings",
    tag = "settings",
    summary = "Get email settings",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = EmailSettingsResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_email_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<EmailSettingsResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check if user is admin (matches Python check_if_admin dependency)
    let requesting_user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_admin = state.db_pool.user_admin_check(requesting_user_id).await?;
    
    if !is_admin {
        return Err(AppError::forbidden("Admin access required"));
    }

    let settings = state.db_pool.get_email_settings().await?;
    match settings {
        Some(mut settings) => {
            settings.password = String::new();
            Ok(Json(settings))
        }
        None => Err(AppError::not_found("Email settings not found")),
    }
}

// Request struct for send_test_email
#[derive(Deserialize, utoipa::ToSchema)]
pub struct SendTestEmailRequest {
    pub server_name: String,
    pub server_port: String,
    pub from_email: String,
    pub encryption: String,
    pub auth_required: bool,
    pub email_username: String,
    pub email_password: String,
    pub to_email: String,
    pub message: String,
}

// Send test email - matches Python api_send_email function exactly (admin only)
#[utoipa::path(
    post,
    path = "/send_test_email",
    tag = "settings",
    summary = "Send test email",
    request_body = SendTestEmailRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn send_test_email(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SendTestEmailRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check if user is admin (matches Python check_if_admin dependency)
    let requesting_user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_admin = state.db_pool.user_admin_check(requesting_user_id).await?;
    
    if !is_admin {
        return Err(AppError::forbidden("Admin access required"));
    }

    let email_status = send_email_internal(&request).await?;
    Ok(Json(serde_json::json!({ "email_status": email_status })))
}

// HTML email template functions
async fn read_logo_as_base64() -> Result<String, AppError> {
    use std::path::Path;
    use tokio::fs;
    
    let logo_file = crate::paths::logo_file();
    let logo_path = Path::new(&logo_file);
    
    if !logo_path.exists() {
        return Err(AppError::internal("Logo file not found"));
    }
    
    let logo_bytes = fs::read(logo_path).await
        .map_err(|e| AppError::internal(&format!("Failed to read logo file: {}", e)))?;
    
    use base64::Engine;
    let base64_logo = base64::engine::general_purpose::STANDARD.encode(&logo_bytes);
    Ok(base64_logo)
}

fn create_html_email_template(subject: &str, content: &str, logo_base64: &str) -> String {
    format!(r#"<!DOCTYPE html>
<html lang="en">
<head>
    <meta charset="UTF-8">
    <meta name="viewport" content="width=device-width, initial-scale=1.0">
    <title>{}</title>
    <style>
        body {{
            font-family: -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, Oxygen, Ubuntu, Cantarell, sans-serif;
            margin: 0;
            padding: 0;
            background-color: #f8f9fa;
            color: #333333;
        }}
        .email-container {{
            max-width: 600px;
            margin: 0 auto;
            background-color: #ffffff;
            border-radius: 8px;
            box-shadow: 0 2px 8px rgba(0, 0, 0, 0.1);
            overflow: hidden;
        }}
        .header {{
            background: linear-gradient(135deg, #539e8a 0%, #4a8b7a 100%);
            padding: 32px 24px;
            text-align: center;
        }}
        .logo {{
            width: 64px;
            height: 64px;
            margin: 0 auto 16px;
            display: block;
            border-radius: 12px;
            background-color: rgba(255, 255, 255, 0.1);
            padding: 8px;
        }}
        .header h1 {{
            color: #ffffff;
            margin: 0;
            font-size: 28px;
            font-weight: 600;
            text-shadow: 0 1px 2px rgba(0, 0, 0, 0.1);
        }}
        .content {{
            padding: 32px 24px;
            line-height: 1.6;
        }}
        .content h2 {{
            color: #539e8a;
            margin: 0 0 16px 0;
            font-size: 22px;
            font-weight: 600;
        }}
        .content p {{
            margin: 0 0 16px 0;
            font-size: 16px;
        }}
        .code-block {{
            background-color: #f8f9fa;
            border: 1px solid #e9ecef;
            border-radius: 6px;
            padding: 16px;
            font-family: 'Courier New', Consolas, monospace;
            font-size: 18px;
            font-weight: 600;
            color: #539e8a;
            text-align: center;
            margin: 24px 0;
            letter-spacing: 2px;
        }}
        .footer {{
            background-color: #f8f9fa;
            padding: 24px;
            text-align: center;
            border-top: 1px solid #e9ecef;
        }}
        .footer p {{
            margin: 0;
            font-size: 14px;
            color: #6c757d;
        }}
        .footer a {{
            color: #539e8a;
            text-decoration: none;
        }}
        .footer a:hover {{
            text-decoration: underline;
        }}
    </style>
</head>
<body>
    <div class="email-container">
        <div class="header">
            <img src="data:image/png;base64,{}" alt="PinePods Logo" class="logo">
            <h1>PinePods</h1>
        </div>
        <div class="content">
            {}
        </div>
        <div class="footer">
            <p>This email was sent from your PinePods server.</p>
            <p>Visit <a href="https://github.com/madeofpendletonwool/PinePods">PinePods on GitHub</a> for more information.</p>
        </div>
    </div>
</body>
</html>"#, subject, logo_base64, content)
}

// Internal email sending function using lettre
async fn send_email_internal(request: &SendTestEmailRequest) -> Result<String, AppError> {
    use lettre::{
        message::{header::ContentType, Message},
        transport::smtp::{authentication::Credentials, client::Tls, client::TlsParameters},
        AsyncSmtpTransport, AsyncTransport, Tokio1Executor,
    };
    use tokio::time::{timeout, Duration};

    // Parse server port
    let port: u16 = request.server_port.parse()
        .map_err(|_| AppError::bad_request("Invalid server port"))?;

    // Read logo and create HTML content
    let logo_base64 = read_logo_as_base64().await.unwrap_or_default();
    let html_content = format!(r#"
        <h2>📧 Test Email</h2>
        <p>This is a test email from your PinePods server to verify your email configuration is working correctly.</p>
        <p><strong>Your message:</strong></p>
        <p style="background-color: #f8f9fa; padding: 16px; border-radius: 6px; border-left: 4px solid #539e8a;">{}</p>
        <p>If you received this email, your email settings are configured properly! 🎉</p>
    "#, request.message);
    
    let html_body = create_html_email_template("Test Email", &html_content, &logo_base64);

    // Create email message with HTML
    let email = Message::builder()
        .from(request.from_email.parse()
            .map_err(|_| AppError::bad_request("Invalid from email"))?)
        .to(request.to_email.parse()
            .map_err(|_| AppError::bad_request("Invalid to email"))?)
        .subject("PinePods - Test Email")
        .header(ContentType::TEXT_HTML)
        .body(html_body)
        .map_err(|e| AppError::internal(&format!("Failed to build email: {}", e)))?;

    // Configure SMTP transport based on encryption
    let mailer = match request.encryption.as_str() {
        "SSL/TLS" => {
            let tls = TlsParameters::new(request.server_name.clone())
                .map_err(|e| AppError::internal(&format!("TLS configuration failed: {}", e)))?;
            
            if request.auth_required {
                let creds = Credentials::new(request.email_username.clone(), request.email_password.clone());
                AsyncSmtpTransport::<Tokio1Executor>::relay(&request.server_name)
                    .map_err(|e| AppError::internal(&format!("SMTP relay configuration failed: {}", e)))?
                    .port(port)
                    .tls(Tls::Wrapper(tls))
                    .credentials(creds)
                    .build()
            } else {
                AsyncSmtpTransport::<Tokio1Executor>::relay(&request.server_name)
                    .map_err(|e| AppError::internal(&format!("SMTP relay configuration failed: {}", e)))?
                    .port(port)
                    .tls(Tls::Wrapper(tls))
                    .build()
            }
        }
        "StartTLS" => {
            let tls = TlsParameters::new(request.server_name.clone())
                .map_err(|e| AppError::internal(&format!("TLS configuration failed: {}", e)))?;
            
            if request.auth_required {
                let creds = Credentials::new(request.email_username.clone(), request.email_password.clone());
                AsyncSmtpTransport::<Tokio1Executor>::relay(&request.server_name)
                    .map_err(|e| AppError::internal(&format!("SMTP relay configuration failed: {}", e)))?
                    .port(port)
                    .tls(Tls::Required(tls))
                    .credentials(creds)
                    .build()
            } else {
                AsyncSmtpTransport::<Tokio1Executor>::relay(&request.server_name)
                    .map_err(|e| AppError::internal(&format!("SMTP relay configuration failed: {}", e)))?
                    .port(port)
                    .tls(Tls::Required(tls))
                    .build()
            }
        }
        _ => {
            // No encryption - use builder_dangerous for unencrypted connections
            if request.auth_required {
                let creds = Credentials::new(request.email_username.clone(), request.email_password.clone());
                AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&request.server_name)
                    .port(port)
                    .credentials(creds)
                    .build()
            } else {
                AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&request.server_name)
                    .port(port)
                    .build()
            }
        }
    };

    // Send the email with timeout
    let email_future = mailer.send(email);
    match timeout(Duration::from_secs(30), email_future).await {
        Ok(Ok(_)) => Ok("Email sent successfully".to_string()),
        Ok(Err(e)) => {
            let error_msg = format!("{}", e);
            
            // Provide more helpful error messages for common issues
            if error_msg.contains("InvalidContentType") || error_msg.contains("corrupt message") {
                let suggestion = if port == 587 {
                    "Port 587 typically requires StartTLS encryption, not SSL/TLS. Try changing encryption to 'StartTLS'."
                } else if port == 465 {
                    "Port 465 typically requires SSL/TLS encryption."
                } else {
                    "This may be a TLS/SSL configuration issue. Verify your encryption settings match your SMTP server requirements."
                };
                Err(AppError::internal(&format!("SMTP connection failed: {}. {}. Original error: {}", 
                    "TLS/SSL handshake error", suggestion, error_msg)))
            } else if error_msg.contains("authentication") || error_msg.contains("auth") {
                Err(AppError::internal(&format!("SMTP authentication failed: {}. Please verify your username and password.", error_msg)))
            } else if error_msg.contains("connection") || error_msg.contains("timeout") {
                Err(AppError::internal(&format!("SMTP connection failed: {}. Please verify server name and port.", error_msg)))
            } else {
                Err(AppError::internal(&format!("Failed to send email: {}", error_msg)))
            }
        },
        Err(_) => Err(AppError::internal("Email sending timed out after 30 seconds. Please check your SMTP server settings and network connectivity.".to_string())),
    }
}

// Request struct for send_email (using database settings)
#[derive(Deserialize, utoipa::ToSchema)]
pub struct SendEmailRequest {
    pub to_email: String,
    pub subject: String,
    pub message: String,
}

// Send email using database settings - matches Python api_send_email function exactly
#[utoipa::path(
    post,
    path = "/send_email",
    tag = "settings",
    summary = "Send email",
    request_body = SendEmailRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn send_email(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SendEmailRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    // Arbitrary recipient/subject/body through the server's SMTP account: admin only.
    crate::handlers::require_admin(&state, &headers).await?;

    // Get email settings from database
    let email_settings = state.db_pool.get_email_settings().await?;
    let settings = match email_settings {
        Some(settings) => settings,
        None => return Err(AppError::not_found("Email settings not found")),
    };

    let email_status = send_email_with_settings(&settings, &request).await?;
    Ok(Json(serde_json::json!({ "email_status": email_status })))
}

// Send email using database settings
pub async fn send_email_with_settings(
    settings: &EmailSettingsResponse,
    request: &SendEmailRequest,
) -> Result<String, AppError> {
    use lettre::{
        message::{header::ContentType, Message},
        transport::smtp::{authentication::Credentials, client::Tls, client::TlsParameters},
        AsyncSmtpTransport, AsyncTransport, Tokio1Executor,
    };
    use tokio::time::{timeout, Duration};

    // Read logo and create HTML content
    let logo_base64 = read_logo_as_base64().await.unwrap_or_default();
    
    // Check if this is a password reset email and format accordingly
    let (html_content, final_subject) = if request.subject.contains("Password Reset") {
        // Extract the reset code from the message
        let reset_code = request.message.trim_start_matches("Your password reset code is ");
        let content = format!(r#"
            <h2>🔐 Password Reset Request</h2>
            <p>You have requested a password reset for your PinePods account.</p>
            <p>Please use the following code to reset your password:</p>
            <div class="code-block">{}</div>
            <p><strong>Important:</strong></p>
            <ul style="margin: 16px 0; padding-left: 20px;">
                <li>This code will expire in <strong>10 minutes</strong></li>
                <li>Only use this code if you requested a password reset</li>
                <li>If you didn't request this, you can safely ignore this email</li>
            </ul>
            <p>For security reasons, never share this code with anyone.</p>
        "#, reset_code);
        (content, "PinePods - Password Reset Code".to_string())
    } else {
        // For other emails, wrap the message content
        let content = format!(r#"
            <h2>📧 {}</h2>
            <div style="background-color: #f8f9fa; padding: 16px; border-radius: 6px; border-left: 4px solid #539e8a;">
                {}
            </div>
        "#, request.subject, request.message.replace("\n", "<br>"));
        (content, request.subject.clone())
    };
    
    let html_body = create_html_email_template(&final_subject, &html_content, &logo_base64);

    // Create email message with HTML
    let email = Message::builder()
        .from(settings.from_email.parse()
            .map_err(|_| AppError::bad_request("Invalid from email in settings"))?)
        .to(request.to_email.parse()
            .map_err(|_| AppError::bad_request("Invalid to email"))?)
        .subject(&final_subject)
        .header(ContentType::TEXT_HTML)
        .body(html_body)
        .map_err(|e| AppError::internal(&format!("Failed to build email: {}", e)))?;

    // Configure SMTP transport based on encryption
    let mailer = match settings.encryption.as_str() {
        "SSL/TLS" => {
            let tls = TlsParameters::new(settings.server_name.clone())
                .map_err(|e| AppError::internal(&format!("TLS configuration failed: {}", e)))?;
            
            if settings.auth_required == 1 {
                let creds = Credentials::new(settings.username.clone(), settings.password.clone());
                AsyncSmtpTransport::<Tokio1Executor>::relay(&settings.server_name)
                    .map_err(|e| AppError::internal(&format!("SMTP relay configuration failed: {}", e)))?
                    .port(settings.server_port as u16)
                    .tls(Tls::Wrapper(tls))
                    .credentials(creds)
                    .build()
            } else {
                AsyncSmtpTransport::<Tokio1Executor>::relay(&settings.server_name)
                    .map_err(|e| AppError::internal(&format!("SMTP relay configuration failed: {}", e)))?
                    .port(settings.server_port as u16)
                    .tls(Tls::Wrapper(tls))
                    .build()
            }
        }
        "StartTLS" => {
            let tls = TlsParameters::new(settings.server_name.clone())
                .map_err(|e| AppError::internal(&format!("TLS configuration failed: {}", e)))?;
            
            if settings.auth_required == 1 {
                let creds = Credentials::new(settings.username.clone(), settings.password.clone());
                AsyncSmtpTransport::<Tokio1Executor>::relay(&settings.server_name)
                    .map_err(|e| AppError::internal(&format!("SMTP relay configuration failed: {}", e)))?
                    .port(settings.server_port as u16)
                    .tls(Tls::Required(tls))
                    .credentials(creds)
                    .build()
            } else {
                AsyncSmtpTransport::<Tokio1Executor>::relay(&settings.server_name)
                    .map_err(|e| AppError::internal(&format!("SMTP relay configuration failed: {}", e)))?
                    .port(settings.server_port as u16)
                    .tls(Tls::Required(tls))
                    .build()
            }
        }
        _ => {
            // No encryption - use builder_dangerous for unencrypted connections
            if settings.auth_required == 1 {
                let creds = Credentials::new(settings.username.clone(), settings.password.clone());
                AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&settings.server_name)
                    .port(settings.server_port as u16)
                    .credentials(creds)
                    .build()
            } else {
                AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&settings.server_name)
                    .port(settings.server_port as u16)
                    .build()
            }
        }
    };

    // Send the email with timeout
    let email_future = mailer.send(email);
    match timeout(Duration::from_secs(30), email_future).await {
        Ok(Ok(_)) => Ok("Email sent successfully".to_string()),
        Ok(Err(e)) => {
            let error_msg = format!("{}", e);
            let port = settings.server_port as u16;
            
            // Provide more helpful error messages for common issues
            if error_msg.contains("InvalidContentType") || error_msg.contains("corrupt message") {
                let suggestion = if port == 587 {
                    "Port 587 typically requires StartTLS encryption, not SSL/TLS. Try changing encryption to 'StartTLS'."
                } else if port == 465 {
                    "Port 465 typically requires SSL/TLS encryption."
                } else {
                    "This may be a TLS/SSL configuration issue. Verify your encryption settings match your SMTP server requirements."
                };
                Err(AppError::internal(&format!("SMTP connection failed: {}. {}. Original error: {}", 
                    "TLS/SSL handshake error", suggestion, error_msg)))
            } else if error_msg.contains("authentication") || error_msg.contains("auth") {
                Err(AppError::internal(&format!("SMTP authentication failed: {}. Please verify your username and password.", error_msg)))
            } else if error_msg.contains("connection") || error_msg.contains("timeout") {
                Err(AppError::internal(&format!("SMTP connection failed: {}. Please verify server name and port.", error_msg)))
            } else {
                Err(AppError::internal(&format!("Failed to send email: {}", error_msg)))
            }
        },
        Err(_) => Err(AppError::internal("Email sending timed out after 30 seconds. Please check your SMTP server settings and network connectivity.".to_string())),
    }
}


// API info response struct - matches Python get_api_info response exactly  
#[derive(Serialize, utoipa::ToSchema)]
pub struct ApiInfo {
    pub apikeyid: i32,
    pub userid: i32,
    pub username: String,
    pub lastfourdigits: String,
    pub created: String,
    pub podcastids: Vec<i32>,
}

// Get API info - matches Python api_get_api_info function exactly
#[utoipa::path(
    get,
    path = "/get_api_info/{user_id}",
    tag = "settings",
    summary = "Get api info",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_api_info(
    State(state): State<AppState>,
    Path(user_id): Path<i32>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization (elevated access or own user)
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if !is_web_key && user_id != user_id_from_api_key {
        return Err(AppError::forbidden("You are not authorized to access these user details"));
    }

    let api_information = state.db_pool.get_api_info(user_id).await?;
    match api_information {
        Some(info) => Ok(Json(serde_json::json!({ "api_info": info }))),
        None => Err(AppError::not_found("User not found")),
    }
}

// Request struct for create_api_key
#[derive(Deserialize, utoipa::ToSchema)]
pub struct CreateApiKeyRequest {
    pub user_id: i32,
    pub rssonly: bool,
    pub podcast_ids: Option<Vec<i32>>,
}

// Create API key - matches Python api_create_api_key function exactly
#[utoipa::path(
    post,
    path = "/create_api_key",
    tag = "settings",
    summary = "Create api key",
    request_body = CreateApiKeyRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn create_api_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateApiKeyRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or own user
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if request.user_id != user_id_from_api_key && !is_web_key {
        return Err(AppError::forbidden("Your API key is either invalid or does not have correct permission"));
    }

    if request.rssonly {
        if let Some(ids) = &request.podcast_ids {
            for &podcast_id in ids {
                if !state.db_pool.verify_podcast_belongs_to_user(podcast_id, request.user_id).await? {
                    return Err(AppError::not_found("Podcast not found"));
                }
            }
        }
        let new_key = state.db_pool.create_rss_key(request.user_id, request.podcast_ids).await?;
        Ok(Json(serde_json::json!({ "rss_key": new_key })))
    } else {
        let new_key = state.db_pool.create_api_key(request.user_id).await?;
        Ok(Json(serde_json::json!({ "api_key": new_key })))
    }
}

// Request struct for delete_api_key
#[derive(Deserialize, utoipa::ToSchema)]
pub struct DeleteApiKeyRequest {
    pub api_id: String,
}

// Delete API key - matches Python api_delete_api_key function exactly
#[utoipa::path(
    delete,
    path = "/delete_api_key",
    tag = "settings",
    summary = "Delete api key",
    request_body = DeleteApiKeyRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn delete_api_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<DeleteApiKeyRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Parse api_id from string (user_id not used for authorization)
    let api_id: i32 = request.api_id.parse()
        .map_err(|_| AppError::bad_request("Invalid api_id format"))?;

    // Check authorization - admins can delete any key (except user ID 1), users can only delete their own keys
    let requesting_user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_requesting_user_admin = state.db_pool.user_admin_check(requesting_user_id).await?;
    
    // Get the owner of the API key being deleted
    let api_key_owner = state.db_pool.get_api_key_owner(api_id).await?;
    
    if api_key_owner.is_none() {
        return Err(AppError::not_found("API key not found"));
    }
    
    let api_key_owner = api_key_owner.unwrap();

    // For debugging - log the values
    info!("🔐 delete_api_key: requesting_user={}, api_key_owner={}, is_admin={}, api_id={}", 
        requesting_user_id, api_key_owner, is_requesting_user_admin, api_id);

    // Authorization logic:
    // - Admin users can delete any key EXCEPT keys belonging to user ID 1 (background tasks)
    // - Regular users can only delete their own keys
    if !is_requesting_user_admin && requesting_user_id != api_key_owner {
        return Err(AppError::forbidden("You are not authorized to access or remove other users api-keys."));
    }

    // Check if the API key to be deleted is the same as the one used in the current request
    if state.db_pool.is_same_api_key(api_id, &api_key).await? {
        return Err(AppError::forbidden("You cannot delete the API key that is currently in use."));
    }

    // Check if the API key belongs to the background task user (user_id 1) - no one can delete these
    if api_key_owner == 1 {
        return Err(AppError::forbidden("Cannot delete background task API key - would break refreshing."));
    }

    // CRITICAL SAFETY CHECK: Ensure the API key owner has at least one other API key (would prevent logins)
    let remaining_keys_count = state.db_pool.count_user_api_keys_excluding(api_key_owner, api_id).await?;
    if remaining_keys_count == 0 {
        if requesting_user_id == api_key_owner {
            return Err(AppError::forbidden("Cannot delete your final API key - you must have at least one key to maintain access."));
        } else {
            return Err(AppError::forbidden("Cannot delete the user's final API key - they must have at least one key to maintain access."));
        }
    }

    // Proceed with deletion if the checks pass
    state.db_pool.delete_api_key(api_id).await?;
    Ok(Json(serde_json::json!({ "detail": "API key deleted." })))
}

// Request struct for backup_user
#[derive(Deserialize, utoipa::ToSchema)]
pub struct BackupUserRequest {
    pub user_id: i32,
}

// Backup user data - matches Python backup_user function exactly
#[utoipa::path(
    post,
    path = "/backup_user",
    tag = "settings",
    summary = "Backup user",
    request_body = BackupUserRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = String),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn backup_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<BackupUserRequest>,
) -> Result<String, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or own user
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if request.user_id != user_id_from_api_key && !is_web_key {
        return Err(AppError::forbidden("You can only make backups for yourself!"));
    }

    let opml_data = state.db_pool.backup_user(request.user_id).await?;
    Ok(opml_data)
}

// Request struct for backup_server
#[derive(Deserialize, utoipa::ToSchema)]
pub struct BackupServerRequest {
    pub database_pass: String,
}

// Backup server data - improved streaming approach for large databases
#[utoipa::path(
    post,
    path = "/backup_server",
    tag = "settings",
    summary = "Backup server",
    request_body = BackupServerRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Backup file download", content_type = "application/octet-stream"),
        (status = 400, description = "Incorrect database password"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 500, description = "Database dump failed"),
    ),
)]
pub async fn backup_server(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<BackupServerRequest>,
) -> Result<axum::response::Response, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check if user is admin (matches Python check_if_admin dependency)
    let requesting_user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_admin = state.db_pool.user_admin_check(requesting_user_id).await?;
    
    if !is_admin {
        return Err(AppError::forbidden("Admin access required"));
    }

    // For large databases, we'll implement streaming export instead of subprocess
    // This avoids loading the entire database into memory at once
    backup_server_streaming(&state, &request.database_pass).await
}

// Use actual pg_dump/mysqldump for reliable backups
async fn backup_server_streaming(
    state: &AppState,
    database_pass: &str,
) -> Result<axum::response::Response, AppError> {
    use axum::response::Response;
    use axum::body::Body;
    use futures::StreamExt;
    use tokio::io::AsyncReadExt;
    use tokio::process::Command;
    use tokio_util::io::ReaderStream;

    if let crate::database::DatabasePool::Sqlite(_) = &state.db_pool {
        // Dump to a temp file, then stream it; the file is unlinked once open.
        let path = std::env::temp_dir().join(format!("pinepods-backup-{}.sql", uuid::Uuid::new_v4()));
        let result = state.db_pool.sqlite_backup_to(&path).await
            .expect("SQLite pool")
            .map_err(|e| e.to_string());
        let file = match result {
            Ok(()) => tokio::fs::File::open(&path).await.map_err(|e| format!("Failed to open backup: {}", e)),
            Err(e) => Err(e),
        };
        let _ = tokio::fs::remove_file(&path).await;
        return Response::builder()
            .status(200)
            .header("content-type", "text/plain; charset=utf-8")
            .header("content-disposition", "attachment; filename=\"pinepods_backup.sql\"")
            .body(Body::from_stream(ReaderStream::new(file.map_err(|e| AppError::internal(format!("Backup failed: {}", e)))?)))
            .map_err(|e| AppError::internal(format!("Failed to build response: {}", e)));
    }

    // Get database connection info from config
    let mut cmd = dialect_match!(&state.db_pool, {
        pg(_) => {
            // Extract connection details from DATABASE_URL or config
            let host = std::env::var("DB_HOST").unwrap_or_else(|_| "localhost".to_string());
            let port = std::env::var("DB_PORT").unwrap_or_else(|_| "5432".to_string());
            let database = std::env::var("DB_NAME").unwrap_or_else(|_| "pinepods".to_string());
            let username = std::env::var("DB_USER").unwrap_or_else(|_| "postgres".to_string());
            
            // Use pg_dump with data-only options (no schema)
            let mut cmd = Command::new("pg_dump");
            cmd.arg("--host").arg(&host)
               .arg("--port").arg(&port)
               .arg("--username").arg(&username)
               .arg("--no-password")
               .arg("--verbose")
               .arg("--data-only")
               .arg("--disable-triggers")
               // Transient login-token tables: never worth backing up (security) and a
               // frequent source of cross-version schema drift on restore.
               .arg("--exclude-table-data=public.\"Sessions\"")
               .arg("--exclude-table-data=public.\"GpodderSessions\"")
               .arg("--format=plain")
               .arg(&database);
            
            // Set password via environment variable
            cmd.env("PGPASSWORD", database_pass);
            
            cmd
        },
        mysql(_) => {
            let host = std::env::var("DB_HOST").unwrap_or_else(|_| "localhost".to_string());
            let port = std::env::var("DB_PORT").unwrap_or_else(|_| "3306".to_string());
            let database = std::env::var("DB_NAME").unwrap_or_else(|_| "pinepods".to_string());
            let username = std::env::var("DB_USER").unwrap_or_else(|_| "root".to_string());
            
            let mut cmd = Command::new("mysqldump");
            cmd.args(crate::database::mysql_cli_target(&host, &port))
               .arg("--user").arg(&username)
               .arg(format!("--password={}", database_pass))
               .arg("--skip-ssl")
               .arg("--default-auth=mysql_native_password")
               .arg("--single-transaction")
               .arg("--routines")
               .arg("--triggers")
               .arg("--complete-insert")
               // Transient login-token tables: never worth backing up (security) and a
               // frequent source of cross-version schema drift on restore.
               .arg(format!("--ignore-table={}.Sessions", database))
               .arg(format!("--ignore-table={}.GpodderSessions", database))
               .arg(&database);
            
            cmd
        },
    });

    let mut child = cmd.stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| AppError::internal(format!("Failed to start backup process: {}", e)))?;

    let mut stdout = child.stdout.take()
        .ok_or_else(|| AppError::internal("Failed to get stdout from backup process"))?;
    let mut stderr = child.stderr.take()
        .ok_or_else(|| AppError::internal("Failed to get stderr from backup process"))?;

    // Drain stderr concurrently so a chatty dump (pg_dump --verbose) can't block on a full pipe.
    let stderr_task = tokio::spawn(async move {
        let mut buf = String::new();
        let _ = stderr.read_to_string(&mut buf).await;
        buf
    });

    // Hold the response until the dump produces output: a bad password or unreachable
    // database exits before writing anything, and must surface as an error, not an empty file.
    let mut first = vec![0u8; 64 * 1024];
    let n = stdout.read(&mut first).await
        .map_err(|e| AppError::internal(format!("Failed to read backup output: {}", e)))?;

    if n == 0 {
        let status = child.wait().await
            .map_err(|e| AppError::internal(format!("Failed to wait for backup process: {}", e)))?;
        let stderr_output = stderr_task.await.unwrap_or_default();
        return Err(backup_failure_error(status.success(), &stderr_output));
    }
    first.truncate(n);

    let first_chunk = futures::stream::once(async move { Ok::<_, std::io::Error>(axum::body::Bytes::from(first)) });
    let body = Body::from_stream(first_chunk.chain(ReaderStream::new(stdout)));

    tokio::spawn(async move {
        let status = child.wait().await;
        let stderr_output = stderr_task.await.unwrap_or_default();
        match status {
            Ok(status) if status.success() => info!("Backup process completed successfully"),
            Ok(status) => warn!("Backup process failed with status {}: {}", status, last_error_line(&stderr_output)),
            Err(e) => warn!("Failed to wait for backup process: {}", e),
        }
    });

    Response::builder()
        .status(200)
        .header("content-type", "text/plain; charset=utf-8")
        .header("content-disposition", "attachment; filename=\"pinepods_backup.sql\"")
        .body(body)
        .map_err(|e| AppError::internal(format!("Failed to build response: {}", e)))
}

/// Last meaningful stderr line from pg_dump/mysqldump (verbose progress lines are noise).
fn last_error_line(stderr: &str) -> &str {
    let lines: Vec<&str> = stderr.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines.iter().rev()
        .find(|l| l.to_lowercase().contains("error"))
        .or(lines.last())
        .copied()
        .unwrap_or("")
}

/// Map a dump that produced no output to a user-facing error.
fn backup_failure_error(exited_ok: bool, stderr: &str) -> AppError {
    let lower = stderr.to_lowercase();
    if lower.contains("password authentication failed")
        || lower.contains("access denied")
        || lower.contains("no password supplied")
    {
        return AppError::bad_request("Incorrect database password");
    }
    let detail = last_error_line(stderr);
    if exited_ok || detail.is_empty() {
        AppError::internal("Backup failed: the database dump produced no output")
    } else {
        AppError::internal(format!("Backup failed: {}", detail))
    }
}

/// RAII guard for the global "restore in progress" flag. Resets the flag on drop so a
/// panic or early return in the restore task can't leave restores permanently blocked.
pub struct RestoreGuard(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl RestoreGuard {
    /// Acquire the guard, or return None if a restore is already running.
    pub fn try_acquire(flag: &std::sync::Arc<std::sync::atomic::AtomicBool>) -> Option<Self> {
        use std::sync::atomic::Ordering;
        match flag.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => Some(RestoreGuard(flag.clone())),
            Err(_) => None,
        }
    }
}

impl Drop for RestoreGuard {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

#[utoipa::path(
    post,
    path = "/restore_server",
    tag = "settings",
    summary = "Restore server",
    request_body(content = String, content_type = "multipart/form-data", description = "Uploaded file"),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn restore_server(
    State(state): State<AppState>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check if user is admin
    let user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_admin = state.db_pool.user_admin_check(user_id).await?;

    if !is_admin {
        return Err(AppError::forbidden("Admin access required"));
    }

    // Refuse to start a second restore while one is already running.
    let restore_guard = RestoreGuard::try_acquire(&state.restore_in_progress)
        .ok_or_else(|| AppError::conflict("A restore is already in progress"))?;

    // Stream the uploaded file to a temp file on the backups volume so memory usage
    // stays bounded for large dumps (a real instance backup can be hundreds of MB).
    // A ".tmp" extension keeps it out of list_backup_files (which only lists ".sql").
    let backup_dir = crate::paths::backups_dir();
    let backup_dir = std::path::Path::new(&backup_dir);
    tokio::fs::create_dir_all(backup_dir).await
        .map_err(|e| AppError::internal(&format!("Failed to create backup directory: {}", e)))?;
    let tmp_path = backup_dir.join(format!(".restore_upload_{}.tmp", uuid::Uuid::new_v4()));

    // Process the multipart form to get the uploaded file and (unused) database password.
    let mut have_file = false;
    let mut _have_password = false;

    while let Some(mut field) = multipart.next_field().await.map_err(|e| AppError::bad_request(&format!("Multipart error: {}", e)))? {
        let name = field.name().unwrap_or("").to_string();

        if name == "backup_file" {
            let filename = field.file_name().unwrap_or("").to_string();

            // Validate file extension
            if !filename.ends_with(".sql") {
                return Err(AppError::bad_request("Only SQL files are allowed"));
            }

            let mut file = tokio::fs::File::create(&tmp_path).await
                .map_err(|e| AppError::internal(&format!("Failed to create temp restore file: {}", e)))?;

            use tokio::io::AsyncWriteExt;
            while let Some(chunk) = field.chunk().await
                .map_err(|e| AppError::bad_request(&format!("Failed to read upload: {}", e)))? {
                if let Err(e) = file.write_all(&chunk).await {
                    let _ = tokio::fs::remove_file(&tmp_path).await;
                    return Err(AppError::internal(&format!("Failed to write upload: {}", e)));
                }
            }
            file.flush().await
                .map_err(|e| AppError::internal(&format!("Failed to flush temp restore file: {}", e)))?;
            have_file = true;
        } else if name == "database_pass" {
            // The uploaded password is ignored; restore uses the DB_PASSWORD env var.
            let _ = field.bytes().await;
            _have_password = true;
        }
    }

    if !have_file {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(AppError::bad_request("No SQL file uploaded"));
    }

    // Run the restore as a tracked progress task so the UI sees real completion (the
    // upload itself can take a while; the restore then runs against the streamed file).
    // The guard is moved into the task and released (via Drop) when it finishes.
    let db_pool = state.db_pool.clone();
    let merged = state.merged_episodes.clone();
    let plugin_state = state.clone();
    let task_id = state.task_spawner.spawn_progress_task(
        "restore_server".to_string(),
        user_id,
        move |reporter| {
            let db_pool = db_pool.clone();
            let tmp_path = tmp_path.clone();
            let merged = merged.clone();
            let plugin_state = plugin_state.clone();
            async move {
                // Must live inside the future: it's only captured if used here, and it has
                // to stay held until the restore ends.
                let _restore_guard = restore_guard;
                reporter.update_progress(10.0, Some("Starting restore...".to_string())).await?;
                reporter.update_progress(50.0, Some("Restoring database...".to_string())).await?;

                let result = db_pool.restore_server_data_from_path(&tmp_path).await;
                merged.reset();
                crate::services::plugins::recheck(&plugin_state).await;

                // Always clean up the temp upload, success or failure.
                if let Err(e) = tokio::fs::remove_file(&tmp_path).await {
                    tracing::warn!("Failed to remove temp restore file {}: {}", tmp_path.display(), e);
                }
                result?;

                reporter.update_progress(100.0, Some("Restore completed successfully".to_string())).await?;
                Ok(serde_json::json!({ "status": "Restore completed successfully" }))
            }
        }
    ).await?;

    Ok(Json(serde_json::json!({
        "message": "Server restore started successfully",
        "task_id": task_id
    })))
}

/// Lightweight restore-status probe. Deliberately reads ONLY the in-memory flag and does
/// no database work and no auth, so it stays responsive even while a restore holds table
/// locks (which blocks every DB-backed request). The frontend polls this to show a
/// full-page "restore in progress" overlay and to auto-reload when it finishes.
#[utoipa::path(
    get,
    path = "/restore_status",
    tag = "settings",
    summary = "Restore status",
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
    ),
)]
pub async fn restore_status(
    State(state): State<AppState>,
) -> Json<serde_json::Value> {
    let in_progress = state.restore_in_progress.load(std::sync::atomic::Ordering::SeqCst);
    Json(serde_json::json!({ "restore_in_progress": in_progress }))
}

// Generate MFA secret - matches Python generate_mfa_secret function exactly
#[utoipa::path(
    get,
    path = "/generate_mfa_secret/{user_id}",
    tag = "settings",
    summary = "Generate mfa secret",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn generate_mfa_secret(
    State(state): State<AppState>,
    Path(user_id): Path<i32>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or own user
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if user_id != user_id_from_api_key && !is_web_key {
        return Err(AppError::forbidden("You can only generate MFA secrets for yourself!"));
    }

    let (secret, qr_code_svg) = state.db_pool.generate_mfa_secret(user_id).await?;
    Ok(Json(serde_json::json!({
        "secret": secret,
        "qr_code_svg": qr_code_svg
    })))
}

// Request struct for verify_temp_mfa
#[derive(Deserialize, utoipa::ToSchema)]
pub struct VerifyTempMfaRequest {
    pub user_id: i32,
    pub mfa_code: String,
}

// Verify temporary MFA code - matches Python verify_temp_mfa function exactly
#[utoipa::path(
    post,
    path = "/verify_temp_mfa",
    tag = "settings",
    summary = "Verify temp mfa",
    request_body = VerifyTempMfaRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn verify_temp_mfa(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<VerifyTempMfaRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or own user
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if request.user_id != user_id_from_api_key && !is_web_key {
        return Err(AppError::forbidden("You can only verify MFA codes for yourself!"));
    }

    let verified = state.db_pool.verify_temp_mfa(request.user_id, &request.mfa_code).await?;
    Ok(Json(serde_json::json!({ "verified": verified })))
}

// Check MFA enabled - matches Python check_mfa_enabled function exactly  
#[utoipa::path(
    get,
    path = "/check_mfa_enabled/{user_id}",
    tag = "settings",
    summary = "Check mfa enabled",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn check_mfa_enabled(
    State(state): State<AppState>,
    Path(user_id): Path<i32>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check for elevated access (admin/web key)
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    
    // If not elevated access, user can only check their own MFA status
    if !is_web_key && user_id != user_id_from_api_key {
        return Err(AppError::forbidden("You are not authorized to check mfa status for other users."));
    }

    let is_enabled = state.db_pool.check_mfa_enabled(user_id).await?;
    Ok(Json(serde_json::json!({"mfa_enabled": is_enabled})))
}

// Request struct for save_mfa_secret
#[derive(Deserialize, utoipa::ToSchema)]
pub struct SaveMfaSecretRequest {
    pub user_id: i32,
    pub mfa_secret: String,
}

// Save MFA secret - matches Python save_mfa_secret function exactly
#[utoipa::path(
    post,
    path = "/save_mfa_secret",
    tag = "settings",
    summary = "Save mfa secret",
    request_body = SaveMfaSecretRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn save_mfa_secret(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SaveMfaSecretRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or own user
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if request.user_id != user_id_from_api_key && !is_web_key {
        return Err(AppError::forbidden("You can only save MFA secrets for yourself!"));
    }

    let success = state.db_pool.save_mfa_secret(request.user_id, &request.mfa_secret).await?;
    Ok(Json(serde_json::json!({ "success": success })))
}

// Delete MFA - matches Python delete_mfa function exactly
#[utoipa::path(
    delete,
    path = "/delete_mfa",
    tag = "settings",
    summary = "Delete mfa",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn delete_mfa(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let success = state.db_pool.delete_mfa_secret(user_id).await?;
    Ok(Json(serde_json::json!({ "success": success })))
}

// Request struct for initiate_nextcloud_login
#[derive(Deserialize, utoipa::ToSchema)]
pub struct InitiateNextcloudLoginRequest {
    pub user_id: i32,
    pub nextcloud_url: String,
}

// Initiate Nextcloud login - matches Python initiate_nextcloud_login function exactly
#[utoipa::path(
    post,
    path = "/initiate_nextcloud_login",
    tag = "settings",
    summary = "Initiate nextcloud login",
    request_body = InitiateNextcloudLoginRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Where to sign in and where to poll for the result", body = crate::database::NextcloudLoginFlow),
        (status = 400, description = "The address didn't answer like a Nextcloud server"),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn initiate_nextcloud_login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<InitiateNextcloudLoginRequest>,
) -> Result<Json<crate::database::NextcloudLoginFlow>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    // Allow the action only if the API key belongs to the user
    if key_id != request.user_id {
        return Err(AppError::forbidden("You are not authorized to initiate this action."));
    }

    let flow = state.db_pool.initiate_nextcloud_login(request.user_id, &request.nextcloud_url).await?;
    Ok(Json(flow))
}

// Request struct for add_nextcloud_server
#[derive(Deserialize, Clone, utoipa::ToSchema)]
pub struct AddNextcloudServerRequest {
    pub user_id: i32,
    pub token: String,
    pub poll_endpoint: String,
    pub nextcloud_url: String,
}

// Add Nextcloud server - matches Python add_nextcloud_server function exactly
#[utoipa::path(
    post,
    path = "/add_nextcloud_server",
    tag = "settings",
    summary = "Add nextcloud server",
    request_body = AddNextcloudServerRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn add_nextcloud_server(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AddNextcloudServerRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    // Allow the action only if the API key belongs to the user
    if key_id != request.user_id {
        return Err(AppError::forbidden("You are not authorized to access these user details"));
    }

    // The current setup stays until the login completes; saving the Nextcloud target replaces it.

    // Create a task for the Nextcloud authentication polling  
    let task_id = state.task_manager.create_task("nextcloud_auth".to_string(), request.user_id).await?;
    
    // Start background polling task using TaskManager
    let state_clone = state.clone();
    let request_clone = request.clone();
    let task_id_clone = task_id.clone();
    tokio::spawn(async move {
        poll_for_auth_completion_background(state_clone, request_clone, task_id_clone).await;
    });

    // Return 200 status code before starting to poll (like Python version)
    Ok(Json(serde_json::json!({ "status": "polling", "task_id": task_id })))
}

// Background task for polling Nextcloud auth completion
async fn poll_for_auth_completion_background(state: AppState, request: AddNextcloudServerRequest, task_id: String) {
    // Update task to indicate polling has started
    if let Err(e) = state.task_manager.update_task_progress(&task_id, 10.0, Some("Starting Nextcloud authentication polling...".to_string())).await {
        error!("Failed to update task progress: {}", e);
    }

    match poll_for_auth_completion(&request.poll_endpoint, &request.token, &state.task_manager, &task_id).await {
        Ok(credentials) => {
            debug!("Nextcloud authentication completed for user {}", request.user_id);
            
            // Update task progress
            if let Err(e) = state.task_manager.update_task_progress(&task_id, 90.0, Some("Authentication successful, saving credentials...".to_string())).await {
                error!("Failed to update task progress: {}", e);
            }
            
            // Extract credentials from the response
            if let (Some(app_password), Some(login_name)) = (
                credentials.get("appPassword").and_then(|v| v.as_str()),
                credentials.get("loginName").and_then(|v| v.as_str())
            ) {
                // Save the real credentials using the database method
                match state.db_pool.save_nextcloud_credentials(request.user_id, &request.nextcloud_url, app_password, login_name).await {
                    Ok(_) => {
                        debug!("Successfully added Nextcloud settings for user {}", request.user_id);
                        if let Err(e) = state.task_manager.complete_task(&task_id, 
                            Some(serde_json::json!({"status": "success", "message": "Nextcloud authentication completed"})), 
                            Some("Nextcloud authentication completed successfully".to_string())).await {
                            error!("Failed to complete task: {}", e);
                        }
                        // First sync with the new server; a failure is recorded on the target.
                        let _ = engine::run_for_user(&state.db_pool, &state.task_spawner, request.user_id, RunMode::Full).await;
                    }
                    Err(e) => {
                        error!("Failed to add Nextcloud settings: {}", e);
                        if let Err(e) = state.task_manager.fail_task(&task_id, format!("Failed to save Nextcloud settings: {}", e)).await {
                            error!("Failed to fail task: {}", e);
                        }
                    }
                }
            } else {
                error!("Missing appPassword or loginName in credentials");
                if let Err(e) = state.task_manager.fail_task(&task_id, "Missing credentials in Nextcloud response".to_string()).await {
                    error!("Failed to fail task: {}", e);
                }
            }
        }
        Err(e) => {
            error!("Nextcloud authentication failed: {}", e);
            if let Err(e) = state.task_manager.fail_task(&task_id, format!("Authentication failed: {}", e)).await {
                error!("Failed to fail task: {}", e);
            }
        }
    }
}

// Poll for auth completion - matches Python poll_for_auth_completion function
async fn poll_for_auth_completion(
    endpoint: &str, 
    token: &str, 
    task_manager: &crate::services::task_manager::TaskManager,
    task_id: &str
) -> Result<serde_json::Value, Box<dyn std::error::Error + Send + Sync>> {
    let client = reqwest::Client::new();
    let payload = serde_json::json!({ "token": token });
    let timeout = std::time::Duration::from_secs(20 * 60); // 20 minutes timeout
    let start_time = std::time::Instant::now();

    let mut poll_count = 0;
    while start_time.elapsed() < timeout {
        poll_count += 1;
        
        // Update progress based on time elapsed (up to 80% during polling)
        let elapsed_secs = start_time.elapsed().as_secs();
        let progress = 10.0 + ((elapsed_secs as f64 / (20.0 * 60.0)) * 70.0).min(70.0);
        let message = format!("Waiting for user to complete authentication... (attempt {})", poll_count);
        
        if let Err(e) = task_manager.update_task_progress(task_id, progress, Some(message)).await {
            error!("Failed to update task progress during polling: {}", e);
        }
        
        match client
            .post(endpoint)
            .json(&payload)
            .header("Content-Type", "application/json")
            .send()
            .await
        {
            Ok(response) => {
                match response.status().as_u16() {
                    200 => {
                        let credentials = response.json::<serde_json::Value>().await?;
                        return Ok(credentials);
                    }
                    404 => {
                        // User hasn't completed auth yet, continue polling
                        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                    }
                    status => {
                        warn!("Polling failed with status code {}", status);
                        return Err(format!("Polling for Nextcloud authentication failed with status {}", status).into());
                    }
                }
            }
            Err(e) => {
                warn!("Connection error, retrying: {}", e);
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            }
        }
    }

    Err("Polling timeout reached".into())
}

// Request struct for verify_gpodder_auth
#[derive(Deserialize, utoipa::ToSchema)]
pub struct VerifyGpodderAuthRequest {
    pub gpodder_url: String,
    pub gpodder_username: String,
    pub gpodder_password: String,
}

// Verify gPodder authentication - matches Python verify_gpodder_auth function exactly
#[utoipa::path(
    post,
    path = "/verify_gpodder_auth",
    tag = "settings",
    summary = "Verify gpodder auth",
    request_body = VerifyGpodderAuthRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn verify_gpodder_auth(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<VerifyGpodderAuthRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // The same login the sync engine does.
    match GpodderTarget::verify(&request.gpodder_url, &request.gpodder_username, &request.gpodder_password).await {
        Ok(()) => Ok(Json(serde_json::json!({"status": "success", "message": "Logged in!"}))),
        Err(AppError::Auth(_)) => Err(AppError::unauthorized("Authentication failed")),
        Err(AppError::BadRequest(m)) => Err(AppError::bad_request(m)),
        Err(e) => {
            warn!("Checking gpodder server credentials failed: {}", e);
            Err(AppError::internal("Couldn't reach the gpodder server"))
        }
    }
}

// Request struct for add_gpodder_server
#[derive(Deserialize, utoipa::ToSchema)]
pub struct AddGpodderServerRequest {
    pub gpodder_url: String,
    pub gpodder_username: String,
    pub gpodder_password: String,
}

// Add gPodder server - matches Python add_gpodder_server function exactly
#[utoipa::path(
    post,
    path = "/add_gpodder_server",
    tag = "settings",
    summary = "Add gpodder server",
    request_body = AddGpodderServerRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn add_gpodder_server(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AddGpodderServerRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let success = state.db_pool.add_gpodder_server(user_id, &request.gpodder_url, &request.gpodder_username, &request.gpodder_password).await?;
    
    if success {
        // First sync in the background; a failure is recorded on the target.
        let (db, tasks) = (state.db_pool.clone(), state.task_spawner.clone());
        tokio::spawn(async move {
            let _ = engine::run_for_user(&db, &tasks, user_id, RunMode::Full).await;
        });
        Ok(Json(serde_json::json!({ "status": "success" })))
    } else {
        Err(AppError::internal("Failed to add gPodder server"))
    }
}

// Get gPodder settings - matches Python get_gpodder_settings function exactly
#[utoipa::path(
    get,
    path = "/get_gpodder_settings/{user_id}",
    tag = "settings",
    summary = "Get gpodder settings",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_gpodder_settings(
    State(state): State<AppState>,
    Path(user_id): Path<i32>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or own user
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if user_id != user_id_from_api_key && !is_web_key {
        return Err(AppError::forbidden("You can only view your own gPodder settings!"));
    }

    let settings = state.db_pool.get_gpodder_settings(user_id).await?;
    match settings {
        Some(settings) => Ok(Json(serde_json::json!({ "data": settings }))),
        None => Err(AppError::not_found("gPodder settings not found")),
    }
}

// Check gPodder settings - matches Python check_gpodder_settings function exactly
#[utoipa::path(
    get,
    path = "/check_gpodder_settings/{user_id}",
    tag = "settings",
    summary = "Check gpodder settings",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn check_gpodder_settings(
    State(state): State<AppState>,
    Path(user_id): Path<i32>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or own user
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if user_id != user_id_from_api_key && !is_web_key {
        return Err(AppError::forbidden("You can only check your own gPodder settings!"));
    }

    let has_settings = state.db_pool.check_gpodder_settings(user_id).await?;
    Ok(Json(serde_json::json!({ "data": has_settings })))
}


// Remove podcast sync - matches Python remove_podcast_sync function exactly
#[derive(Debug, serde::Deserialize, utoipa::ToSchema)]
pub struct RemoveSyncRequest {
    pub user_id: i32,
}

#[utoipa::path(
    delete,
    path = "/remove_podcast_sync",
    tag = "settings",
    summary = "Remove podcast sync",
    request_body = RemoveSyncRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn remove_podcast_sync(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<RemoveSyncRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check if the user has permission to modify this user's data
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if request.user_id != user_id_from_api_key && !is_web_key {
        return Err(AppError::forbidden("You are not authorized to modify these user settings"));
    }

    // Remove the sync settings
    let success = state.db_pool.remove_gpodder_settings(request.user_id).await?;
    
    if success {
        Ok(Json(serde_json::json!({
            "success": true,
            "message": "Podcast sync settings removed successfully"
        })))
    } else {
        Err(AppError::internal("Failed to remove podcast sync settings"))
    }
}

// === NEW ENDPOINTS - REMAINING SETTINGS ===

// Request struct for add_custom_podcast
#[derive(Deserialize, utoipa::ToSchema)]
pub struct CustomPodcastRequest {
    pub feed_url: String,
    pub user_id: i32,
    pub username: Option<String>,
    pub password: Option<String>,
    pub youtube_channel: Option<bool>,
    pub feed_cutoff: Option<i32>,
}

// Request struct for notification_settings
#[derive(Deserialize, utoipa::ToSchema)]
pub struct NotificationSettingsRequest {
    pub user_id: i32,
    pub platform: String,
    pub enabled: bool,
    pub ntfy_topic: Option<String>,
    pub ntfy_server_url: Option<String>,
    pub ntfy_username: Option<String>,
    pub ntfy_password: Option<String>,
    pub ntfy_access_token: Option<String>,
    pub gotify_url: Option<String>,
    pub gotify_token: Option<String>,
    pub http_url: Option<String>,
    pub http_token: Option<String>,
    pub http_method: Option<String>,
}

// Request struct for test_notification
#[derive(Deserialize, utoipa::ToSchema)]
pub struct NotificationTestRequest {
    pub user_id: i32,
    pub platform: String,
}

// Request struct for add_oidc_provider
#[derive(Deserialize, utoipa::ToSchema)]
pub struct OidcProviderRequest {
    pub provider_name: String,
    pub client_id: String,
    pub client_secret: String,
    pub authorization_url: String,
    pub token_url: String,
    pub user_info_url: String,
    pub button_text: String,
    pub scope: String,
    pub button_color: String,
    pub button_text_color: String,
    pub icon_svg: Option<String>,
    pub name_claim: Option<String>,
    pub email_claim: Option<String>,
    pub username_claim: Option<String>,
    pub roles_claim: Option<String>,
    pub user_role: Option<String>,
    pub admin_role: Option<String>,
}

// Query structs for user_id parameters
#[derive(Deserialize, utoipa::IntoParams)]
pub struct UserIdQuery {
    pub user_id: i32,
}

#[derive(Deserialize, utoipa::IntoParams)]
pub struct StartpageQuery {
    pub user_id: i32,
    pub startpage: Option<String>,
}

// Add custom podcast - matches Python add_custom_podcast function exactly
#[utoipa::path(
    post,
    path = "/add_custom_podcast",
    tag = "settings",
    summary = "Add custom podcast",
    request_body = CustomPodcastRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn add_custom_podcast(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CustomPodcastRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - user can only add podcasts for themselves
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if request.user_id != user_id_from_api_key && !is_web_key {
        return Err(AppError::forbidden("You can only add podcasts for yourself!"));
    }

    // YouTube channels go through the channel path whether or not the client said so, since
    // a channel page isn't a feed.
    let channel = crate::handlers::youtube::parse_channel_ref(&request.feed_url);
    if channel.is_some() || request.youtube_channel.unwrap_or(false) {
        crate::services::demo::ensure_allowed(&state)?;
        let channel = channel.ok_or_else(|| AppError::bad_request(
            "Not a YouTube channel. Use a link like https://www.youtube.com/@name or https://www.youtube.com/channel/UC…",
        ))?;
        let channel_id = crate::handlers::youtube::resolve_channel_id(channel).await?;
        let (podcast_id, _) = crate::handlers::youtube::subscribe_channel(
            &state,
            request.user_id,
            &channel_id,
            request.feed_cutoff.unwrap_or(30),
        )
        .await?;
        let podcast_details = state.db_pool.get_podcast_details(request.user_id, podcast_id).await?;
        return Ok(Json(serde_json::json!({ "data": podcast_details })));
    }

    // Regular podcast feed handling. Blank credentials are no credentials, and are stored as such.
    let (username, password) = match crate::services::http::feed_credentials(request.username.as_deref(), request.password.as_deref()) {
        Some((user, pass)) => (Some(user), Some(pass)),
        None => (None, None),
    };
    let (podcast_values, feed_body) = state.db_pool.get_podcast_values_with_body(
        &request.feed_url,
        request.user_id,
        username,
        password,
    ).await?;

    // Add podcast with 30 episode cutoff (matches Python default)
    let (podcast_id, _) = state.db_pool.add_podcast_from_values(
        &podcast_values,
        request.user_id,
        30,
        username,
        password,
        Some(&feed_body),
        crate::services::sync::SyncOrigin::Pinepods,
    ).await?;

    // Get complete podcast details for response
    let podcast_details = state.db_pool.get_podcast_details(request.user_id, podcast_id).await?;

    Ok(Json(serde_json::json!({ "data": podcast_details })))
}


// Get notification settings - matches Python notification_settings GET function exactly
#[utoipa::path(
    get,
    path = "/user/notification_settings",
    tag = "settings",
    summary = "Get notification settings",
    params(UserIdQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_notification_settings(
    State(state): State<AppState>,
    Query(query): Query<UserIdQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if query.user_id != user_id_from_api_key && !is_web_key {
        return Err(AppError::forbidden("You can only view your own notification settings!"));
    }

    let settings = state.db_pool.get_notification_settings(query.user_id).await?;
    Ok(Json(serde_json::json!({ "settings": settings })))
}

// Update notification settings - matches Python notification_settings PUT function exactly
#[utoipa::path(
    put,
    path = "/user/notification_settings",
    tag = "settings",
    summary = "Update notification settings",
    request_body = NotificationSettingsRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn update_notification_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<NotificationSettingsRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if request.user_id != user_id_from_api_key && !is_web_key {
        return Err(AppError::forbidden("You can only update your own notification settings!"));
    }

    state.db_pool.update_notification_settings(
        request.user_id,
        &request.platform,
        request.enabled,
        request.ntfy_topic.as_deref(),
        request.ntfy_server_url.as_deref(),
        request.ntfy_username.as_deref(),
        request.ntfy_password.as_deref(),
        request.ntfy_access_token.as_deref(),
        request.gotify_url.as_deref(),
        request.gotify_token.as_deref(),
        request.http_url.as_deref(),
        request.http_token.as_deref(),
        request.http_method.as_deref()
    ).await?;
    Ok(Json(serde_json::json!({ "detail": "Notification settings updated successfully" })))
}

// Test notification - matches Python test_notification function exactly
#[utoipa::path(
    post,
    path = "/user/test_notification",
    tag = "settings",
    summary = "Test notification",
    request_body = NotificationTestRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn test_notification(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<NotificationTestRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if request.user_id != user_id_from_api_key && !is_web_key {
        return Err(AppError::forbidden("You can only test your own notifications!"));
    }

    // Get notification settings and send test notification
    let settings = state.db_pool.get_notification_settings(request.user_id).await?;
    
    // Find settings for the specific platform
    let platform_settings = settings.iter()
        .find(|s| s.get("platform").and_then(|p| p.as_str()) == Some(&request.platform))
        .ok_or_else(|| AppError::bad_request(&format!("No settings found for platform: {}", request.platform)))?;
    
    let success = state.notification_manager.send_test_notification(request.user_id, &request.platform, platform_settings).await?;
    
    if success {
        Ok(Json(serde_json::json!({ "detail": "Test notification sent successfully" })))
    } else {
        Err(AppError::bad_request("Failed to send test notification - check your settings"))
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct OidcDiscoveryRequest {
    /// Issuer URL or full .well-known/openid-configuration URL
    pub url: String,
}

// Fetch a provider's OpenID discovery document so the settings form can fill in its endpoints
#[utoipa::path(
    post,
    path = "/oidc_discovery",
    tag = "settings",
    summary = "Discover oidc provider endpoints",
    request_body = OidcDiscoveryRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::services::oidc::OidcDiscovery),
        (status = 400, description = "Discovery document could not be fetched or parsed"),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn discover_oidc_provider(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<OidcDiscoveryRequest>,
) -> Result<Json<crate::services::oidc::OidcDiscovery>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if !state.db_pool.user_admin_check(user_id).await? {
        return Err(AppError::forbidden("Admin access required to discover OIDC providers"));
    }

    crate::services::oidc::discover(&request.url)
        .await
        .map(Json)
        .map_err(|e| AppError::bad_request(&e))
}

// Add OIDC provider - matches Python add_oidc_provider function exactly  
#[utoipa::path(
    post,
    path = "/add_oidc_provider",
    tag = "settings",
    summary = "Add oidc provider",
    request_body = OidcProviderRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn add_oidc_provider(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<OidcProviderRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check if user is admin - OIDC provider management requires admin access
    let user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_admin = state.db_pool.user_admin_check(user_id).await?;

    if !is_admin {
        return Err(AppError::forbidden("Admin access required to add OIDC providers"));
    }

    let provider_id = state.db_pool.add_oidc_provider(
        &request.provider_name,
        &request.client_id,
        &request.client_secret,
        &request.authorization_url,
        &request.token_url,
        &request.user_info_url,
        &request.button_text,
        &request.scope,
        &request.button_color,
        &request.button_text_color,
        request.icon_svg.as_deref().unwrap_or(""),
        request.name_claim.as_deref().unwrap_or("name"),
        request.email_claim.as_deref().unwrap_or("email"),
        request.username_claim.as_deref().unwrap_or("preferred_username"),
        request.roles_claim.as_deref().unwrap_or(""),
        request.user_role.as_deref().unwrap_or(""),
        request.admin_role.as_deref().unwrap_or(""),
        false // initialized_from_env = false (added via UI)
    ).await?;
    Ok(Json(serde_json::json!({ "provider_id": provider_id })))
}

// Update OIDC provider - updates an existing provider
#[utoipa::path(
    put,
    path = "/update_oidc_provider/{provider_id}",
    tag = "settings",
    summary = "Update oidc provider",
    params(("provider_id" = i32, Path)),
    request_body = OidcProviderRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn update_oidc_provider(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(provider_id): Path<i32>,
    Json(request): Json<OidcProviderRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check if user is admin - OIDC provider management requires admin access
    let user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_admin = state.db_pool.user_admin_check(user_id).await?;

    if !is_admin {
        return Err(AppError::forbidden("Admin access required to update OIDC providers"));
    }

    // Only update client_secret if it's not empty
    let client_secret_to_update = if request.client_secret.is_empty() {
        None
    } else {
        Some(request.client_secret.as_str())
    };

    let success = state.db_pool.update_oidc_provider(
        provider_id,
        &request.provider_name,
        &request.client_id,
        client_secret_to_update,
        &request.authorization_url,
        &request.token_url,
        &request.user_info_url,
        &request.button_text,
        &request.scope,
        &request.button_color,
        &request.button_text_color,
        request.icon_svg.as_deref().unwrap_or(""),
        request.name_claim.as_deref().unwrap_or("name"),
        request.email_claim.as_deref().unwrap_or("email"),
        request.username_claim.as_deref().unwrap_or("preferred_username"),
        request.roles_claim.as_deref().unwrap_or(""),
        request.user_role.as_deref().unwrap_or(""),
        request.admin_role.as_deref().unwrap_or("")
    ).await?;

    if success {
        Ok(Json(serde_json::json!({ "message": "OIDC provider updated successfully" })))
    } else {
        Err(AppError::not_found("OIDC provider not found"))
    }
}

// List OIDC providers - matches Python list_oidc_providers function exactly
#[utoipa::path(
    get,
    path = "/list_oidc_providers",
    tag = "settings",
    summary = "List oidc providers",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn list_oidc_providers(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    // Instance auth configuration (admin settings tab).
    crate::handlers::require_admin(&state, &headers).await?;

    let providers = state.db_pool.list_oidc_providers().await?;
    Ok(Json(serde_json::json!({ "providers": providers })))
}

// Remove OIDC provider - matches Python remove_oidc_provider function exactly
#[utoipa::path(
    post,
    path = "/remove_oidc_provider",
    tag = "settings",
    summary = "Remove oidc provider",
    request_body(content = i32, content_type = "application/json"),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn remove_oidc_provider(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(provider_id): Json<i32>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check if user is admin - OIDC provider management requires admin access
    let user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_admin = state.db_pool.user_admin_check(user_id).await?;

    if !is_admin {
        return Err(AppError::forbidden("Admin access required to remove OIDC providers"));
    }

    // Check if provider was initialized from environment variables
    let is_env_initialized = state.db_pool.is_oidc_provider_env_initialized(provider_id).await?;
    if is_env_initialized {
        return Err(AppError::forbidden("Cannot remove OIDC provider that was initialized from environment variables. Providers created from docker-compose environment variables are protected from removal to prevent login issues."));
    }

    let success = state.db_pool.remove_oidc_provider(provider_id).await?;
    
    if success {
        Ok(Json(serde_json::json!({ "message": "OIDC provider removed successfully" })))
    } else {
        Err(AppError::not_found("OIDC provider not found"))
    }
}

// Get startpage - matches Python startpage GET function exactly
#[utoipa::path(
    get,
    path = "/startpage",
    tag = "settings",
    summary = "Get startpage",
    params(UserIdQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_startpage(
    State(state): State<AppState>,
    Query(query): Query<UserIdQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if query.user_id != user_id_from_api_key && !is_web_key {
        return Err(AppError::forbidden("You can only view your own startpage setting!"));
    }

    let startpage = state.db_pool.get_startpage(query.user_id).await?;
    Ok(Json(serde_json::json!({ "StartPage": startpage })))
}

// Update startpage - matches Python startpage POST function exactly
#[utoipa::path(
    post,
    path = "/startpage",
    tag = "settings",
    summary = "Update startpage",
    params(StartpageQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn update_startpage(
    State(state): State<AppState>,
    Query(query): Query<StartpageQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if query.user_id != user_id_from_api_key && !is_web_key {
        return Err(AppError::forbidden("You can only update your own startpage setting!"));
    }

    let startpage = query.startpage.unwrap_or_else(|| "home".to_string());
    state.db_pool.update_startpage(query.user_id, &startpage).await?;
    
    Ok(Json(serde_json::json!({
        "success": true,
        "message": "StartPage updated successfully"
    })))
}

// Request struct for set_podcast_playback_speed - matches Python SetPlaybackSpeedPodcast model
#[derive(Deserialize, utoipa::ToSchema)]
pub struct SetPlaybackSpeedPodcast {
    pub user_id: i32,
    pub podcast_id: i32,
    pub playback_speed: f64,
}

// Set podcast playback speed - matches Python api_set_podcast_playback_speed endpoint
#[utoipa::path(
    post,
    path = "/podcast/set_playback_speed",
    tag = "settings",
    summary = "Set podcast playback speed",
    request_body = SetPlaybackSpeedPodcast,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn set_podcast_playback_speed(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SetPlaybackSpeedPodcast>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or user can only modify their own podcasts
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only modify your own podcasts."));
    }

    state.db_pool.set_podcast_playback_speed(request.user_id, request.podcast_id, request.playback_speed).await?;

    Ok(Json(serde_json::json!({ "detail": "Default podcast playback speed updated." })))
}

// Request struct for clear_podcast_playback_speed
#[derive(Deserialize, utoipa::ToSchema)]
pub struct ClearPlaybackSpeedPodcast {
    pub user_id: i32,
    pub podcast_id: i32,
}

// Clear podcast playback speed - resets the podcast back to the global default
#[utoipa::path(
    post,
    path = "/clear_podcast_playback_speed",
    tag = "settings",
    summary = "Clear podcast playback speed",
    request_body = ClearPlaybackSpeedPodcast,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn clear_podcast_playback_speed(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<ClearPlaybackSpeedPodcast>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or user can only modify their own podcasts
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only modify your own podcasts."));
    }

    state.db_pool.clear_podcast_playback_speed(request.user_id, request.podcast_id).await?;

    Ok(Json(serde_json::json!({ "message": "Podcast playback speed reset to global default." })))
}

// Request struct for set_podcast_auto_download_delete_days (#655)
#[derive(Deserialize, utoipa::ToSchema)]
pub struct SetAutoDownloadDeleteDaysPodcast {
    pub user_id: i32,
    pub podcast_id: i32,
    pub days: i32,
}

// Set per-podcast server-download retention override (#655)
#[utoipa::path(
    post,
    path = "/podcast/set_auto_download_delete_days",
    tag = "settings",
    summary = "Set podcast auto-delete downloads days",
    request_body = SetAutoDownloadDeleteDaysPodcast,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn set_podcast_auto_download_delete_days(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SetAutoDownloadDeleteDaysPodcast>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or user can only modify their own podcasts
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only modify your own podcasts."));
    }

    let days = request.days.max(0);
    state.db_pool.set_podcast_auto_download_delete_days(request.user_id, request.podcast_id, days).await?;

    Ok(Json(serde_json::json!({ "detail": "Podcast auto-delete downloads setting updated." })))
}

// Request struct for clear_podcast_auto_download_delete_days (#655)
#[derive(Deserialize, utoipa::ToSchema)]
pub struct ClearAutoDownloadDeleteDaysPodcast {
    pub user_id: i32,
    pub podcast_id: i32,
}

// Clear per-podcast auto-delete override - resets the podcast back to the global default (#655)
#[utoipa::path(
    post,
    path = "/clear_podcast_auto_download_delete_days",
    tag = "settings",
    summary = "Clear podcast auto-delete downloads days",
    request_body = ClearAutoDownloadDeleteDaysPodcast,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn clear_podcast_auto_download_delete_days(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<ClearAutoDownloadDeleteDaysPodcast>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or user can only modify their own podcasts
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only modify your own podcasts."));
    }

    state.db_pool.clear_podcast_auto_download_delete_days(request.user_id, request.podcast_id).await?;

    Ok(Json(serde_json::json!({ "message": "Podcast auto-delete downloads reset to global default." })))
}

// "Delete server downloads when I finish an episode": the user's default (no podcast_id) or a
// podcast's effective value and whether it overrides the default.
#[derive(Deserialize, utoipa::ToSchema)]
pub struct GetAutoDeleteOnCompleteRequest {
    pub user_id: i32,
    pub podcast_id: Option<i32>,
}

#[utoipa::path(
    post,
    path = "/get_auto_delete_on_complete",
    tag = "settings",
    summary = "Get delete-downloads-when-finished",
    request_body = GetAutoDeleteOnCompleteRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "`enabled` and, for a podcast, whether it is `customized`", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_auto_delete_on_complete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<GetAutoDeleteOnCompleteRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only view your own settings."));
    }

    let (enabled, customized) = state.db_pool.get_auto_delete_on_complete(request.user_id, request.podcast_id).await?;
    Ok(Json(serde_json::json!({ "enabled": enabled, "customized": customized })))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct SetAutoDeleteOnCompleteUser {
    pub user_id: i32,
    pub enabled: bool,
}

#[utoipa::path(
    post,
    path = "/user/set_auto_delete_on_complete",
    tag = "settings",
    summary = "Set delete-downloads-when-finished (user default)",
    request_body = SetAutoDeleteOnCompleteUser,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn set_auto_delete_on_complete_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SetAutoDeleteOnCompleteUser>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only modify your own settings."));
    }

    state.db_pool.set_auto_delete_on_complete_user(request.user_id, request.enabled).await?;
    Ok(Json(serde_json::json!({ "detail": "Delete-when-finished setting updated." })))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct SetUseGravatar {
    pub user_id: i32,
    pub enabled: bool,
}

#[utoipa::path(
    post,
    path = "/user/set_use_gravatar",
    tag = "settings",
    summary = "Set whether the user's Gravatar is shown",
    request_body = SetUseGravatar,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn set_use_gravatar(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SetUseGravatar>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only modify your own settings."));
    }

    state.db_pool.set_use_gravatar(request.user_id, request.enabled).await?;
    Ok(Json(serde_json::json!({ "detail": "Gravatar setting updated." })))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct SetAutoDeleteOnCompletePodcast {
    pub user_id: i32,
    pub podcast_id: i32,
    /// `null` goes back to the user's default.
    pub enabled: Option<bool>,
}

#[utoipa::path(
    post,
    path = "/podcast/set_auto_delete_on_complete",
    tag = "settings",
    summary = "Set or clear a podcast's delete-downloads-when-finished",
    request_body = SetAutoDeleteOnCompletePodcast,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn set_podcast_auto_delete_on_complete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SetAutoDeleteOnCompletePodcast>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only modify your own podcasts."));
    }

    state.db_pool.set_podcast_auto_delete_on_complete(request.user_id, request.podcast_id, request.enabled).await?;
    Ok(Json(serde_json::json!({ "detail": "Podcast delete-when-finished setting updated." })))
}

// "Keep only the newest automatic downloads": the user's default (no podcast_id) or a podcast's
// effective number and whether it overrides the default. 0 keeps all.
#[derive(Deserialize, utoipa::ToSchema)]
pub struct GetKeepLatestDownloadsRequest {
    pub user_id: i32,
    pub podcast_id: Option<i32>,
}

#[utoipa::path(
    post,
    path = "/get_keep_latest_downloads",
    tag = "settings",
    summary = "Get how many automatic downloads are kept",
    request_body = GetKeepLatestDownloadsRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "`count` (0 = all) and, for a podcast, whether it is `customized`", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_keep_latest_downloads(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<GetKeepLatestDownloadsRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only view your own settings."));
    }

    let (count, customized) = state.db_pool.get_keep_latest_downloads(request.user_id, request.podcast_id).await?;
    Ok(Json(serde_json::json!({ "count": count, "customized": customized })))
}

const MAX_KEEP_LATEST: i32 = 1000;

fn check_keep_latest(count: i32) -> Result<(), AppError> {
    if (0..=MAX_KEEP_LATEST).contains(&count) {
        Ok(())
    } else {
        Err(AppError::bad_request(format!("The number of downloads to keep must be between 0 and {MAX_KEEP_LATEST}")))
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct SetKeepLatestDownloadsUser {
    pub user_id: i32,
    /// 0 keeps all.
    pub count: i32,
}

#[utoipa::path(
    post,
    path = "/user/set_keep_latest_downloads",
    tag = "settings",
    summary = "Set how many automatic downloads are kept (user default)",
    request_body = SetKeepLatestDownloadsUser,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn set_keep_latest_downloads_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SetKeepLatestDownloadsUser>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only modify your own settings."));
    }
    check_keep_latest(request.count)?;

    state.db_pool.set_keep_latest_downloads_user(request.user_id, request.count).await?;
    Ok(Json(serde_json::json!({ "detail": "Automatic downloads to keep updated." })))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct SetKeepLatestDownloadsPodcast {
    pub user_id: i32,
    pub podcast_id: i32,
    /// 0 keeps all; `null` goes back to the user's default.
    pub count: Option<i32>,
}

#[utoipa::path(
    post,
    path = "/podcast/set_keep_latest_downloads",
    tag = "settings",
    summary = "Set or clear how many automatic downloads a podcast keeps",
    request_body = SetKeepLatestDownloadsPodcast,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn set_podcast_keep_latest_downloads(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SetKeepLatestDownloadsPodcast>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only modify your own podcasts."));
    }
    if let Some(count) = request.count {
        check_keep_latest(count)?;
    }

    state.db_pool.set_podcast_keep_latest_downloads(request.user_id, request.podcast_id, request.count).await?;
    Ok(Json(serde_json::json!({ "detail": "Podcast's automatic downloads to keep updated." })))
}

// Request struct for enable_auto_download - matches Python AutoDownloadRequest model
#[derive(Deserialize, utoipa::ToSchema)]
pub struct AutoDownloadRequest {
    pub podcast_id: i32,
    pub auto_download: bool,
    pub user_id: i32,
}

// Enable/disable auto download for podcast - matches Python api_enable_auto_download endpoint
#[utoipa::path(
    post,
    path = "/enable_auto_download",
    tag = "settings",
    summary = "Enable auto download",
    request_body = AutoDownloadRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn enable_auto_download(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AutoDownloadRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - user can only modify their own podcasts
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    if key_id != request.user_id {
        return Err(AppError::forbidden("You can only modify your own podcasts."));
    }

    state.db_pool.enable_auto_download(request.podcast_id, request.auto_download, request.user_id).await?;

    Ok(Json(serde_json::json!({ "detail": "Auto-download status updated." })))
}

// Request struct for enable_auto_queue (#648)
#[derive(Deserialize, utoipa::ToSchema)]
pub struct AutoQueueRequest {
    pub podcast_id: i32,
    pub auto_queue: bool,
    pub user_id: i32,
}

// Enable/disable auto-queue new episodes for podcast (#648)
#[utoipa::path(
    post,
    path = "/enable_auto_queue",
    tag = "settings",
    summary = "Enable auto queue",
    request_body = AutoQueueRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn enable_auto_queue(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AutoQueueRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - user can only modify their own podcasts
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    if key_id != request.user_id {
        return Err(AppError::forbidden("You can only modify your own podcasts."));
    }

    state.db_pool.enable_auto_queue(request.podcast_id, request.auto_queue, request.user_id).await?;

    Ok(Json(serde_json::json!({ "detail": "Auto-queue status updated." })))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct PodcastPriorityRequest {
    pub podcast_id: i32,
    pub user_id: i32,
    /// From -2 (lowest) to 2 (highest). 0 is normal.
    #[schema(minimum = -2, maximum = 2)]
    pub priority: i32,
}

/// Set how high new episodes of a podcast go in the queue. Read it with `get_auto_queue_status`.
#[utoipa::path(
    post,
    path = "/set_podcast_priority",
    tag = "settings",
    summary = "Set a podcast's priority",
    request_body = PodcastPriorityRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 400, description = "Priority out of range"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Another user's podcast"),
        (status = 404, description = "Podcast not found"),
    ),
)]
pub async fn set_podcast_priority(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<PodcastPriorityRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if key_id != request.user_id {
        return Err(AppError::forbidden("You can only modify your own podcasts."));
    }
    if !(-2..=2).contains(&request.priority) {
        return Err(AppError::bad_request("Priority must be between -2 and 2."));
    }
    if state.db_pool.get_podcast_priority(request.podcast_id, request.user_id).await?.is_none() {
        return Err(AppError::not_found("Podcast not found"));
    }
    state.db_pool.set_podcast_priority(request.podcast_id, request.user_id, request.priority).await?;

    Ok(Json(serde_json::json!({ "detail": "Podcast priority updated." })))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct AutoQueueFilterRequest {
    pub podcast_id: i32,
    pub user_id: i32,
    /// Leave out episodes whose title contains any of these (any case). 50 at most, of 100
    /// characters each.
    #[serde(default)]
    pub skip_phrases: Vec<String>,
    /// Shortest episode to queue, in minutes; empty or 0 for no limit.
    pub min_minutes: Option<i32>,
    /// Longest episode to queue, in minutes; empty or 0 for no limit.
    pub max_minutes: Option<i32>,
}

/// Set which new episodes of a podcast auto-queue leaves out. Read it with `get_auto_queue_status`.
#[utoipa::path(
    post,
    path = "/set_auto_queue_filter",
    tag = "settings",
    summary = "Set a podcast's auto queue filter",
    request_body = AutoQueueFilterRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The filter as stored", body = AutoQueueFilter),
        (status = 400, description = "Invalid lengths, or too many or too long phrases"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Another user's podcast"),
        (status = 404, description = "Podcast not found"),
    ),
)]
pub async fn set_auto_queue_filter(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AutoQueueFilterRequest>,
) -> Result<Json<AutoQueueFilter>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if key_id != request.user_id {
        return Err(AppError::forbidden("You can only modify your own podcasts."));
    }
    let filter = AutoQueueFilter {
        skip_phrases: request.skip_phrases,
        min_minutes: request.min_minutes,
        max_minutes: request.max_minutes,
    }
    .normalized()?;
    if state.db_pool.auto_queue_filter(request.podcast_id, request.user_id).await?.is_none() {
        return Err(AppError::not_found("Podcast not found"));
    }
    state.db_pool.set_auto_queue_filter(request.podcast_id, request.user_id, &filter).await?;

    Ok(Json(filter))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct AutoPlayNextRequest {
    pub podcast_id: i32,
    pub auto_play_next: bool,
    pub user_id: i32,
}

// Enable/disable auto play next for podcast
#[utoipa::path(
    post,
    path = "/enable_auto_play_next",
    tag = "settings",
    summary = "Enable auto play next",
    request_body = AutoPlayNextRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn enable_auto_play_next(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AutoPlayNextRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    if key_id != request.user_id {
        return Err(AppError::forbidden("You can only modify your own podcasts."));
    }

    state.db_pool.enable_auto_play_next(request.podcast_id, request.auto_play_next, request.user_id).await?;

    Ok(Json(serde_json::json!({ "detail": "Auto-play-next status updated." })))
}

// Request struct for toggle_podcast_notifications - matches Python TogglePodcastNotificationData model
#[derive(Deserialize, utoipa::ToSchema)]
pub struct TogglePodcastNotificationData {
    pub user_id: i32,
    pub podcast_id: i32,
    pub enabled: bool,
}

// Toggle podcast notifications - matches Python api_toggle_podcast_notifications endpoint
#[utoipa::path(
    put,
    path = "/podcast/toggle_notifications",
    tag = "settings",
    summary = "Toggle podcast notifications",
    request_body = TogglePodcastNotificationData,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn toggle_podcast_notifications(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<TogglePodcastNotificationData>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or user can only modify their own podcasts
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("Invalid API key"));
    }

    let success = state.db_pool.toggle_podcast_notifications(request.user_id, request.podcast_id, request.enabled).await?;

    if success {
        Ok(Json(serde_json::json!({ "detail": "Notification settings updated successfully" })))
    } else {
        Ok(Json(serde_json::json!({ "detail": "Failed to update notification settings" })))
    }
}

// Request struct for toggle_podcast_favorite
#[derive(Deserialize, utoipa::ToSchema)]
pub struct TogglePodcastFavoriteData {
    pub user_id: i32,
    pub podcast_id: i32,
    pub is_favorite: bool,
}

// Toggle podcast favorite status
#[utoipa::path(
    put,
    path = "/podcast/toggle_favorite",
    tag = "settings",
    summary = "Toggle podcast favorite",
    request_body = TogglePodcastFavoriteData,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn toggle_podcast_favorite(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<TogglePodcastFavoriteData>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("Invalid API key"));
    }

    let success = state.db_pool.toggle_podcast_favorite(request.user_id, request.podcast_id, request.is_favorite).await?;

    if success {
        Ok(Json(serde_json::json!({ "detail": "Favorite status updated successfully" })))
    } else {
        Ok(Json(serde_json::json!({ "detail": "Failed to update favorite status" })))
    }
}

// Request struct for adjust_skip_times - matches Python SkipTimesRequest model
#[derive(Deserialize, utoipa::ToSchema)]
pub struct SkipTimesRequest {
    pub podcast_id: i32,
    #[serde(default)]
    pub start_skip: i32,
    #[serde(default)]
    pub end_skip: i32,
    pub user_id: i32,
}

// Adjust skip times for podcast - matches Python api_adjust_skip_times endpoint
#[utoipa::path(
    post,
    path = "/adjust_skip_times",
    tag = "settings",
    summary = "Adjust skip times",
    request_body = SkipTimesRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn adjust_skip_times(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SkipTimesRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or user can only modify their own podcasts
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only modify your own podcasts."));
    }

    state.db_pool.adjust_skip_times(request.podcast_id, request.start_skip, request.end_skip, request.user_id).await?;

    Ok(Json(serde_json::json!({ "detail": "Skip times updated." })))
}

// Report whether AI features can be used, so clients can show or hide them. `available` is the
// one to gate on: the sidecar is connected and an admin hasn't turned AI off.
#[utoipa::path(
    get,
    path = "/ai_status",
    tag = "settings",
    summary = "Which AI features (sidecar, transcription and ad-detection backends) are available",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn ai_status(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    use crate::services::ai_settings::{ad_route, asr_route, get_ai_settings, AiRoute};
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    let sidecar = state.ai_available.is_available();
    let enabled = state.ai_available.is_enabled();
    let route = asr_route(&state.db_pool).await;
    let ads_route = ad_route(&state.db_pool).await;
    let settings = get_ai_settings(&state.db_pool).await.ok();
    // Each capability needs its remote backend (with a URL), or the sidecar plus a model for it. Ad
    // removal also needs transcripts.
    let transcription_ready = enabled
        && match route {
            AiRoute::Remote => true,
            AiRoute::Sidecar => sidecar && settings.as_ref().map_or(true, |s| !s.transcription_model.is_empty()),
            AiRoute::Unconfigured => false,
        };
    let ad_detection_available = enabled
        && match ads_route {
            AiRoute::Remote => true,
            AiRoute::Sidecar => sidecar,
            AiRoute::Unconfigured => false,
        };
    let ad_removal_ready = transcription_ready
        && ad_detection_available
        && (ads_route == AiRoute::Remote
            || settings.as_ref().is_some_and(|s| s.llm_model.as_deref().is_some_and(|m| !m.is_empty())));
    let downloads_enabled = state.downloads_enabled().await.unwrap_or(false);
    let auto = crate::services::ai_settings::auto_defaults(&state.db_pool).await;
    // Questions about transcripts, and summaries: clients show nothing of them unless ready.
    let ask = crate::services::ask::available(&state).await;
    Ok(Json(serde_json::json!({
        "ask_ready": ask.is_some(),
        "ask_remote": ask.is_some_and(|m| m.remote),
        "available": sidecar || transcription_ready || ad_removal_ready,
        "sidecar_available": sidecar,
        "enabled": enabled,
        "connected": state.ai_available.is_connected(),
        "remote_transcription": route == AiRoute::Remote,
        "remote_ad_detection": ads_route == AiRoute::Remote,
        "transcription_ready": transcription_ready,
        "ad_detection_available": ad_detection_available,
        "ad_removal_ready": ad_removal_ready,
        "downloads_enabled": downloads_enabled,
        "auto_transcribe_all": auto.auto_transcribe_all,
        "auto_detect_ads_all": auto.auto_detect_ads_all,
        "auto_queued_only": auto.auto_queued_only,
        "auto_chapters": auto.auto_chapters,
    })))
}

// ---- Transcription endpoints (#726) ----

// Manually (re-)transcribe an episode via the configured transcription backend
#[derive(Deserialize, utoipa::ToSchema)]
pub struct TranscribeEpisodeRequest {
    pub episode_id: i32,
    pub user_id: i32,
    #[serde(default)]
    pub force: bool,
    /// The id is a YouTube video's.
    #[serde(default)]
    pub is_youtube: bool,
}

#[utoipa::path(
    post,
    path = "/transcribe_episode",
    tag = "settings",
    summary = "Transcribe an episode (AI sidecar or OpenAI-compatible server)",
    request_body = TranscribeEpisodeRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
        (status = 503, description = "AI service unavailable"),
    ),
)]
pub async fn transcribe_episode(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<TranscribeEpisodeRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only process your own episodes."));
    }
    crate::handlers::require_episode_owner(&state, request.user_id, request.episode_id, request.is_youtube).await?;
    if !crate::services::ai_client::transcription_available(&state.ai_available, &state.db_pool).await {
        return Err(AppError::service_unavailable("Transcription is not available."));
    }

    let media = MediaRef::new(request.episode_id, request.is_youtube);
    let task_id = state
        .task_spawner
        .spawn_transcribe_episode(media, request.user_id, request.force)
        .await?;

    Ok(Json(serde_json::json!({ "task_id": task_id, "detail": "Transcription started." })))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct BulkTranscribeEpisodesRequest {
    pub episode_ids: Vec<i32>,
    pub user_id: i32,
    /// Re-transcribe episodes that already have a transcript.
    #[serde(default)]
    pub force: bool,
}

/// Queue transcriptions for several episodes. They run one at a time; episodes that already
/// have a transcript are skipped unless `force` is set.
#[utoipa::path(
    post,
    path = "/bulk_transcribe_episodes",
    tag = "settings",
    summary = "Queue transcriptions for several episodes",
    request_body = BulkTranscribeEpisodesRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Queued; one task id per episode", body = serde_json::Value),
        (status = 400, description = "No episodes given"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "An episode isn't one of the user's"),
        (status = 503, description = "AI service unavailable"),
    ),
)]
pub async fn bulk_transcribe_episodes(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<BulkTranscribeEpisodesRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only process your own episodes."));
    }
    let mut episode_ids = request.episode_ids;
    let mut seen = std::collections::HashSet::new();
    episode_ids.retain(|id| seen.insert(*id));
    if episode_ids.is_empty() {
        return Err(AppError::bad_request("No episodes given."));
    }
    crate::handlers::require_episodes_owner(&state, request.user_id, &episode_ids, false).await?;
    if !crate::services::ai_client::transcription_available(&state.ai_available, &state.db_pool).await {
        return Err(AppError::service_unavailable("Transcription is not available."));
    }

    let count = episode_ids.len();
    let task_ids = state
        .task_spawner
        .spawn_bulk_transcribe(episode_ids.into_iter().map(MediaRef::Episode).collect(), request.user_id, request.force)
        .await?;

    Ok(Json(serde_json::json!({
        "task_ids": task_ids,
        "detail": format!("Queued {} episode{} for transcription.", count, if count == 1 { "" } else { "s" }),
    })))
}

// Read the stored generated transcript for an episode
#[derive(Deserialize, utoipa::IntoParams)]
pub struct EpisodeTranscriptQuery {
    pub episode_id: i32,
    pub user_id: i32,
    /// The id is a YouTube video's.
    #[serde(default)]
    pub is_youtube: bool,
}

#[utoipa::path(
    get,
    path = "/episode_transcript",
    tag = "settings",
    summary = "Get an episode's generated transcript, and the one the user uploaded",
    params(EpisodeTranscriptQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_episode_transcript(
    State(state): State<AppState>,
    Query(query): Query<EpisodeTranscriptQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if key_id != query.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only view your own episodes."));
    }
    crate::handlers::require_episode_owner(&state, query.user_id, query.episode_id, query.is_youtube).await?;

    let media = MediaRef::new(query.episode_id, query.is_youtube);
    let transcript = crate::services::transcription::get_episode_transcript(&state.db_pool, media)
        .await
        .map_err(|e| AppError::internal(&e))?;
    // Only episodes can have an uploaded one.
    let uploaded = match media {
        MediaRef::Episode(id) => crate::services::uploaded_transcripts::get(&state.db_pool, id, query.user_id).await?,
        MediaRef::Video(_) => None,
    };

    // Apps look for `is_youtube`: a server without it took the video's number for an episode's.
    Ok(Json(serde_json::json!({ "transcript": transcript, "uploaded": uploaded, "is_youtube": media.is_video() })))
}

#[derive(Deserialize, utoipa::IntoParams)]
pub struct EpisodeTranscriptExportQuery {
    pub episode_id: i32,
    pub user_id: i32,
    /// The id is a YouTube video's.
    #[serde(default)]
    pub is_youtube: bool,
    /// File format: srt, vtt or txt.
    // A String, parsed after the key check, so a bad key gets 401 rather than 400.
    #[param(value_type = crate::services::transcription::TranscriptFormat, inline)]
    pub format: String,
}

/// Download an episode's generated transcript as a subtitle or text file.
#[utoipa::path(
    get,
    path = "/episode_transcript_export",
    tag = "settings",
    summary = "Download the generated transcript as SRT, WebVTT or plain text",
    params(EpisodeTranscriptExportQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "The transcript file", content_type = "text/plain"),
        (status = 401, description = "Invalid or missing API key"),
        (status = 404, description = "No finished transcript for this episode"),
    ),
)]
pub async fn export_episode_transcript(
    State(state): State<AppState>,
    Query(query): Query<EpisodeTranscriptExportQuery>,
    headers: HeaderMap,
) -> Result<axum::response::Response, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if key_id != query.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only view your own episodes."));
    }
    crate::handlers::require_episode_owner(&state, query.user_id, query.episode_id, query.is_youtube).await?;
    let format: crate::services::transcription::TranscriptFormat =
        serde_json::from_value(serde_json::Value::String(query.format.to_ascii_lowercase()))
            .map_err(|_| AppError::bad_request("format must be srt, vtt or txt"))?;

    let media = MediaRef::new(query.episode_id, query.is_youtube);
    let body = crate::services::transcription::export_episode_transcript(&state.db_pool, media, format)
        .await
        .map_err(|e| AppError::internal(&e))?
        .ok_or_else(|| AppError::not_found("This episode has no finished transcript."))?;

    let kind = if media.is_video() { "video" } else { "episode" };
    let filename = format!("{}-{}-transcript.{}", kind, query.episode_id, format.extension());
    axum::response::Response::builder()
        .header(axum::http::header::CONTENT_TYPE, format.content_type())
        .header(axum::http::header::CONTENT_DISPOSITION, format!("attachment; filename=\"{}\"", filename))
        .body(axum::body::Body::from(body))
        .map_err(|e| AppError::internal(&format!("Failed to build response: {}", e)))
}

// Per-podcast auto-transcribe opt-in (get + set)
#[derive(Deserialize, utoipa::ToSchema)]
pub struct AutoTranscribeRequest {
    pub podcast_id: i32,
    pub user_id: i32,
    #[serde(default)]
    pub enabled: bool,
    /// Transcribe (and detect ads) only for episodes added to the queue, not for every new one.
    /// Left as it is when absent.
    #[serde(default)]
    pub queued_only: Option<bool>,
}

#[utoipa::path(
    post,
    path = "/adjust_auto_transcribe",
    tag = "settings",
    summary = "Set per-podcast auto-transcribe",
    request_body = AutoTranscribeRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn adjust_auto_transcribe(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AutoTranscribeRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only modify your own podcasts."));
    }

    crate::services::transcription::set_auto_transcribe(
        &state.db_pool, request.podcast_id, request.user_id, request.enabled, request.queued_only,
    )
    .await?;

    Ok(Json(serde_json::json!({ "detail": "Auto-transcribe updated." })))
}

#[derive(Deserialize, utoipa::IntoParams)]
pub struct AutoTranscribeQuery {
    pub podcast_id: i32,
    pub user_id: i32,
}

#[utoipa::path(
    get,
    path = "/get_auto_transcribe",
    tag = "settings",
    summary = "Get per-podcast auto-transcribe setting",
    params(AutoTranscribeQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_auto_transcribe(
    State(state): State<AppState>,
    Query(query): Query<AutoTranscribeQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if key_id != query.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only view your own podcasts."));
    }

    crate::handlers::require_podcast_owner(&state, query.user_id, query.podcast_id).await?;
    let (enabled, queued_only) = crate::services::transcription::get_auto_transcribe(&state.db_pool, query.podcast_id).await?;

    Ok(Json(serde_json::json!({ "enabled": enabled, "queued_only": queued_only })))
}

// ---- Silence-trim / skip-segment endpoints (#727) ----

fn default_silence_threshold() -> i32 { 2 }

// Per-podcast silence-trim settings
#[derive(Deserialize, utoipa::ToSchema)]
pub struct SilenceTrimRequest {
    pub podcast_id: i32,
    pub user_id: i32,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_silence_threshold")]
    pub threshold: i32,
}

#[utoipa::path(
    post,
    path = "/adjust_silence_trim",
    tag = "settings",
    summary = "Set per-podcast silence-trim (enable + threshold)",
    request_body = SilenceTrimRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn adjust_silence_trim(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SilenceTrimRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only modify your own podcasts."));
    }

    crate::services::audio_processing::set_trim_silence(
        &state.db_pool, request.podcast_id, request.user_id, request.enabled, request.threshold,
    )
    .await
    .map_err(|e| AppError::internal(&e))?;

    Ok(Json(serde_json::json!({ "detail": "Silence trim settings updated." })))
}

// Read per-podcast silence-trim settings
#[derive(Deserialize, utoipa::IntoParams)]
pub struct SilenceTrimQuery {
    pub podcast_id: i32,
    pub user_id: i32,
}

#[utoipa::path(
    get,
    path = "/get_silence_trim",
    tag = "settings",
    summary = "Get per-podcast silence-trim settings",
    params(SilenceTrimQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_silence_trim(
    State(state): State<AppState>,
    Query(query): Query<SilenceTrimQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if key_id != query.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only view your own podcasts."));
    }

    crate::handlers::require_podcast_owner(&state, query.user_id, query.podcast_id).await?;
    let (enabled, threshold) =
        crate::services::audio_processing::get_trim_silence(&state.db_pool, query.podcast_id)
            .await
            .map_err(|e| AppError::internal(&e))?;

    Ok(Json(serde_json::json!({ "enabled": enabled, "threshold": threshold })))
}

// Read all skip segments (silence, and later ads) the player should auto-skip for an episode
#[derive(Deserialize, utoipa::IntoParams)]
pub struct SkipSegmentsQuery {
    pub episode_id: i32,
    pub user_id: i32,
    /// `episode_id` is a YouTube video. Its segments are the ads AI found, and SponsorBlock's when the user has that on.
    #[serde(default)]
    pub is_youtube: bool,
}

#[utoipa::path(
    get,
    path = "/episode_skip_segments",
    tag = "settings",
    summary = "Get auto-skip segments for an episode",
    params(SkipSegmentsQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_episode_skip_segments(
    State(state): State<AppState>,
    Query(query): Query<SkipSegmentsQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if key_id != query.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only view your own episodes."));
    }
    crate::handlers::require_episode_owner(&state, query.user_id, query.episode_id, query.is_youtube).await?;
    let media = MediaRef::new(query.episode_id, query.is_youtube);
    if let MediaRef::Video(id) = media {
        let sponsorblock = crate::services::sponsorblock::available(&state.config);
        let segments = crate::services::sponsorblock::video_segments(&state.db_pool, query.user_id, id, sponsorblock).await?;
        // `is_youtube` tells apps that this server didn't take the video's number for an episode's.
        // Every copy of a video is the same, so there's no `ad_audio` to hold ads back for.
        return Ok(Json(serde_json::json!({ "segments": segments, "ad_audio": null, "is_youtube": true })));
    }

    // Per-user view: enriches each segment with its DB id and (for ads) the requesting user's
    // effective status, so the player and transcript review UI share one shape.
    let segments = crate::services::ad_detection::get_episode_skip_segments_for_user(
        &state.db_pool, query.user_id, media,
    )
    .await
    .map_err(|e| AppError::internal(&e))?;

    // Which audio copy the ad times fit, so players can hold off skipping on a copy whose ads
    // sit elsewhere (dynamically inserted ads differ between fetches).
    let audio = if segments.iter().any(|s| s.kind == crate::services::ad_detection::KIND_AD) {
        Some(crate::services::ad_detection::ad_audio_match(&state.db_pool, query.user_id, query.episode_id).await)
    } else {
        None
    };

    Ok(Json(serde_json::json!({ "segments": segments, "ad_audio": audio })))
}

// Manually (re-)run silence detection for one episode as a tracked background task
#[derive(Deserialize, utoipa::ToSchema)]
pub struct DetectSilenceRequest {
    pub episode_id: i32,
    pub user_id: i32,
    #[serde(default)]
    pub force: bool,
}

#[utoipa::path(
    post,
    path = "/detect_silence",
    tag = "settings",
    summary = "Run silence detection for an episode",
    request_body = DetectSilenceRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn detect_silence(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<DetectSilenceRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only process your own episodes."));
    }
    crate::handlers::require_episode_owner(&state, request.user_id, request.episode_id, false).await?;

    let task_id = state
        .task_spawner
        .spawn_detect_silence(request.episode_id, request.user_id, request.force)
        .await?;

    Ok(Json(serde_json::json!({ "task_id": task_id, "detail": "Silence detection started." })))
}

// ---- Ad-detection endpoints (#790) ----

// Manually (re-)detect ads for an episode via the AI sidecar (transcribes first if needed)
#[derive(Deserialize, utoipa::ToSchema)]
pub struct DetectAdsRequest {
    pub episode_id: i32,
    pub user_id: i32,
    #[serde(default)]
    pub force: bool,
    /// Download the episode to the server first (when it isn't) and detect ads on that copy, so
    /// ad times match what the user plays.
    #[serde(default)]
    pub download_first: bool,
    /// The id is a YouTube video's.
    #[serde(default)]
    pub is_youtube: bool,
}

#[utoipa::path(
    post,
    path = "/detect_ads",
    tag = "settings",
    summary = "Detect ads for an episode (remote LLM or AI sidecar)",
    request_body = DetectAdsRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
        (status = 503, description = "AI service unavailable"),
    ),
)]
pub async fn detect_ads(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<DetectAdsRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only process your own episodes."));
    }
    crate::handlers::require_episode_owner(&state, request.user_id, request.episode_id, request.is_youtube).await?;
    if !crate::services::ai_client::ad_detection_available(&state.ai_available, &state.db_pool).await {
        return Err(AppError::service_unavailable("Ad detection is not available."));
    }

    let media = MediaRef::new(request.episode_id, request.is_youtube);
    // Every copy of a video is the same, so only an episode's download matters.
    if request.download_first
        && !media.is_video()
        && !state.db_pool.check_downloaded(request.user_id, request.episode_id, false).await?
    {
        if !state.downloads_enabled().await? {
            return Err(AppError::forbidden("Server downloads are disabled by the administrator."));
        }
        crate::services::ad_detection::request_detect_after_download(request.episode_id, request.user_id);
        let task_id = state.task_spawner.spawn_download_podcast_episode(request.episode_id, request.user_id).await?;
        return Ok(Json(serde_json::json!({
            "task_id": task_id,
            "waiting_for_download": true,
            "detail": "Downloading to the server; ads will be detected on that copy when it finishes.",
        })));
    }

    let task_id = state
        .task_spawner
        .spawn_detect_ads(media, request.user_id, request.force)
        .await?;

    Ok(Json(serde_json::json!({ "task_id": task_id, "detail": "Ad detection started." })))
}

// Per-user confirm/deny of a detected ad segment
#[derive(Deserialize, utoipa::ToSchema)]
pub struct AdSegmentReviewRequest {
    pub segment_id: i32,
    pub user_id: i32,
    pub status: String, // "confirmed" | "rejected"
    /// The segment is on a YouTube video.
    #[serde(default)]
    pub is_youtube: bool,
}

#[utoipa::path(
    post,
    path = "/adjust_ad_segment_review",
    tag = "settings",
    summary = "Confirm or deny a detected ad segment (per-user)",
    request_body = AdSegmentReviewRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn adjust_ad_segment_review(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AdSegmentReviewRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only review your own ad segments."));
    }
    let media = crate::services::ad_detection::segment_media(&state.db_pool, request.segment_id)
        .await
        .map_err(|e| AppError::internal(&e))?
        .filter(|m| m.is_video() == request.is_youtube)
        .ok_or_else(|| AppError::not_found("Segment not found"))?;
    crate::handlers::require_episode_owner(&state, request.user_id, media.id(), media.is_video()).await?;

    crate::services::ad_detection::set_ad_segment_review(
        &state.db_pool, request.user_id, request.segment_id, &request.status,
    )
    .await
    .map_err(|e| AppError::bad_request(e))?;

    Ok(Json(serde_json::json!({ "detail": "Ad review updated." })))
}

// Per-podcast auto-ad-detect opt-in (get + set)
#[derive(Deserialize, utoipa::ToSchema)]
pub struct AutoAdDetectRequest {
    pub podcast_id: i32,
    pub user_id: i32,
    #[serde(default)]
    pub enabled: bool,
}

#[utoipa::path(
    post,
    path = "/adjust_auto_ad_detect",
    tag = "settings",
    summary = "Set per-podcast auto-ad-detect",
    request_body = AutoAdDetectRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn adjust_auto_ad_detect(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AutoAdDetectRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only modify your own podcasts."));
    }

    crate::services::ad_detection::set_auto_ad_detect(
        &state.db_pool, request.podcast_id, request.user_id, request.enabled,
    )
    .await
    .map_err(|e| AppError::internal(&e))?;

    Ok(Json(serde_json::json!({ "detail": "Auto ad-detect updated." })))
}

#[derive(Deserialize, utoipa::IntoParams)]
pub struct AutoAdDetectQuery {
    pub podcast_id: i32,
    pub user_id: i32,
}

#[utoipa::path(
    get,
    path = "/get_auto_ad_detect",
    tag = "settings",
    summary = "Get per-podcast auto-ad-detect setting",
    params(AutoAdDetectQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_auto_ad_detect(
    State(state): State<AppState>,
    Query(query): Query<AutoAdDetectQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if key_id != query.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only view your own podcasts."));
    }

    crate::handlers::require_podcast_owner(&state, query.user_id, query.podcast_id).await?;
    let enabled = crate::services::ad_detection::get_auto_ad_detect(&state.db_pool, query.podcast_id)
        .await
        .map_err(|e| AppError::internal(&e))?;

    Ok(Json(serde_json::json!({ "enabled": enabled })))
}

// Per-podcast ad-skip auto-activate (skip immediately vs. require confirmation)
#[derive(Deserialize, utoipa::ToSchema)]
pub struct AdSkipAutoActivateRequest {
    pub podcast_id: i32,
    pub user_id: i32,
    #[serde(default)]
    pub enabled: bool,
}

#[utoipa::path(
    post,
    path = "/adjust_ad_skip_auto_activate",
    tag = "settings",
    summary = "Set per-podcast ad-skip auto-activate",
    request_body = AdSkipAutoActivateRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn adjust_ad_skip_auto_activate(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AdSkipAutoActivateRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only modify your own podcasts."));
    }

    crate::services::ad_detection::set_ad_skip_auto_activate(
        &state.db_pool, request.podcast_id, request.user_id, request.enabled,
    )
    .await
    .map_err(|e| AppError::internal(&e))?;

    Ok(Json(serde_json::json!({ "detail": "Ad-skip auto-activate updated." })))
}

#[derive(Deserialize, utoipa::IntoParams)]
pub struct AdSkipAutoActivateQuery {
    pub podcast_id: i32,
    pub user_id: i32,
}

#[utoipa::path(
    get,
    path = "/get_ad_skip_auto_activate",
    tag = "settings",
    summary = "Get per-podcast ad-skip auto-activate setting",
    params(AdSkipAutoActivateQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_ad_skip_auto_activate(
    State(state): State<AppState>,
    Query(query): Query<AdSkipAutoActivateQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    if key_id != query.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only view your own podcasts."));
    }

    crate::handlers::require_podcast_owner(&state, query.user_id, query.podcast_id).await?;
    let enabled = crate::services::ad_detection::get_ad_skip_auto_activate(&state.db_pool, query.podcast_id)
        .await
        .map_err(|e| AppError::internal(&e))?;

    Ok(Json(serde_json::json!({ "enabled": enabled })))
}

// Per-podcast extra ad detection rules (admin-only; they follow the podcast's feed URL, so
// every subscriber's copy gets them)
#[derive(Deserialize, utoipa::IntoParams)]
pub struct PodcastAdPromptQuery {
    pub podcast_id: i32,
}

#[utoipa::path(
    get,
    path = "/podcast_ad_prompt",
    tag = "settings",
    summary = "Get a podcast's extra ad detection rules (admin)",
    params(PodcastAdPromptQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Admin access required"),
    ),
)]
pub async fn get_podcast_ad_prompt(
    State(state): State<AppState>,
    Query(query): Query<PodcastAdPromptQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if !state.db_pool.user_admin_check(key_id).await? {
        return Err(AppError::forbidden("Admin access required."));
    }

    let prompt = crate::services::ad_detection::get_podcast_ad_prompt(&state.db_pool, query.podcast_id)
        .await
        .map_err(|e| AppError::internal(&e))?;
    Ok(Json(serde_json::json!({ "prompt": prompt })))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct PodcastAdPromptRequest {
    pub podcast_id: i32,
    #[serde(default)]
    pub prompt: String,
}

#[utoipa::path(
    post,
    path = "/podcast_ad_prompt",
    tag = "settings",
    summary = "Set a podcast's extra ad detection rules (admin)",
    request_body = PodcastAdPromptRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Admin access required"),
    ),
)]
pub async fn set_podcast_ad_prompt(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<PodcastAdPromptRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if !state.db_pool.user_admin_check(key_id).await? {
        return Err(AppError::forbidden("Admin access required."));
    }

    crate::services::ad_detection::set_podcast_ad_prompt(&state.db_pool, request.podcast_id, &request.prompt)
        .await
        .map_err(|e| AppError::bad_request(&e))?;
    Ok(Json(serde_json::json!({ "detail": "Podcast ad detection rules updated." })))
}

// ---- AI settings + model management (admin-only) ----

#[utoipa::path(
    get,
    path = "/ai_settings",
    tag = "settings",
    summary = "Get global AI settings (admin)",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Admin access required"),
    ),
)]
pub async fn get_ai_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if !state.db_pool.user_admin_check(key_id).await? {
        return Err(AppError::forbidden("Admin access required."));
    }

    let settings = crate::services::ai_settings::get_ai_settings(&state.db_pool)
        .await
        .map_err(|e| AppError::internal(&e))?;

    Ok(Json(serde_json::json!({ "settings": settings })))
}

#[utoipa::path(
    post,
    path = "/ai_settings",
    tag = "settings",
    summary = "Update global AI settings (admin)",
    request_body = crate::services::ai_settings::AiSettingsUpdate,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Admin access required"),
    ),
)]
pub async fn update_ai_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<crate::services::ai_settings::AiSettingsUpdate>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if !state.db_pool.user_admin_check(key_id).await? {
        return Err(AppError::forbidden("Admin access required."));
    }

    crate::services::ai_settings::set_ai_settings(&state.db_pool, request)
        .await
        .map_err(|e| AppError::internal(&e))?;

    Ok(Json(serde_json::json!({ "detail": "AI settings updated." })))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct AiEnabledRequest {
    pub enabled: bool,
}

#[utoipa::path(
    post,
    path = "/ai_enabled",
    tag = "settings",
    summary = "Turn every AI feature on or off for the server (admin)",
    request_body = AiEnabledRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Admin access required"),
    ),
)]
pub async fn set_ai_enabled(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AiEnabledRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if !state.db_pool.user_admin_check(key_id).await? {
        return Err(AppError::forbidden("Admin access required."));
    }

    crate::services::ai_settings::set_ai_enabled(&state.db_pool, request.enabled)
        .await
        .map_err(|e| AppError::internal(&e))?;
    state.ai_available.set_enabled(request.enabled);

    Ok(Json(serde_json::json!({ "enabled": request.enabled })))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct AiAutoDefaultsRequest {
    #[serde(default)]
    pub auto_transcribe_all: Option<bool>,
    #[serde(default)]
    pub auto_detect_ads_all: Option<bool>,
    /// Transcribe and detect ads only for episodes in a user's queue, not for every new one.
    #[serde(default)]
    pub auto_queued_only: Option<bool>,
    /// Make chapters for transcribed episodes that have none. Needs a language model.
    #[serde(default)]
    pub auto_chapters: Option<bool>,
}

#[utoipa::path(
    post,
    path = "/ai_auto_defaults",
    tag = "settings",
    summary = "Auto-transcribe / auto-detect ads on every podcast, on top of per-podcast opt-ins (admin)",
    request_body = AiAutoDefaultsRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::services::ai_settings::AutoDefaults),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Admin access required"),
    ),
)]
pub async fn set_ai_auto_defaults(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AiAutoDefaultsRequest>,
) -> Result<Json<crate::services::ai_settings::AutoDefaults>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if !state.db_pool.user_admin_check(key_id).await? {
        return Err(AppError::forbidden("Admin access required."));
    }
    let auto = crate::services::ai_settings::set_auto_defaults(
        &state.db_pool,
        request.auto_transcribe_all,
        request.auto_detect_ads_all,
        request.auto_queued_only,
        request.auto_chapters,
    )
    .await
    .map_err(|e| AppError::internal(&e))?;
    Ok(Json(auto))
}

#[utoipa::path(
    get,
    path = "/ytdlp_settings",
    tag = "settings",
    summary = "Get yt-dlp management settings + current version (admin)",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Admin access required"),
    ),
)]
pub async fn get_ytdlp_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if !state.db_pool.user_admin_check(key_id).await? {
        return Err(AppError::forbidden("Admin access required."));
    }

    let settings = crate::services::ytdlp::get_settings(&state.db_pool)
        .await
        .map_err(|e| AppError::internal(&e))?;
    // Live version is best-effort; None if the binary is missing/broken (surfaced in the UI).
    let version = crate::services::ytdlp::current_version().await.ok();

    Ok(Json(serde_json::json!({ "settings": settings, "version": version })))
}

#[utoipa::path(
    post,
    path = "/ytdlp_settings",
    tag = "settings",
    summary = "Update yt-dlp management settings (admin)",
    request_body = crate::services::ytdlp::YtDlpSettingsUpdate,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Admin access required"),
    ),
)]
pub async fn update_ytdlp_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<crate::services::ytdlp::YtDlpSettingsUpdate>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if !state.db_pool.user_admin_check(key_id).await? {
        return Err(AppError::forbidden("Admin access required."));
    }

    crate::services::ytdlp::set_settings(&state.db_pool, &request)
        .await
        .map_err(|e| AppError::internal(&e))?;

    Ok(Json(serde_json::json!({ "detail": "yt-dlp settings updated." })))
}

#[utoipa::path(
    post,
    path = "/ytdlp_update",
    tag = "settings",
    summary = "Trigger an immediate yt-dlp self-update (admin)",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Admin access required"),
    ),
)]
pub async fn trigger_ytdlp_update(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if !state.db_pool.user_admin_check(key_id).await? {
        return Err(AppError::forbidden("Admin access required."));
    }

    // Runs synchronously (a self-update takes a few seconds) so the button gets immediate
    // feedback; the result is also persisted for the settings page. A failed update keeps the
    // existing working binary.
    match crate::services::ytdlp::update_and_record(&state.db_pool).await {
        Ok(version) => Ok(Json(serde_json::json!({
            "success": true,
            "version": version,
            "detail": format!("yt-dlp updated to {}", version),
        }))),
        Err(e) => Ok(Json(serde_json::json!({
            "success": false,
            "detail": format!("Update failed: {}", e),
        }))),
    }
}

#[derive(Deserialize, utoipa::IntoParams)]
pub struct AiModelsQuery {
    pub remote_url: Option<String>,
}

#[utoipa::path(
    get,
    path = "/ai_models",
    tag = "settings",
    summary = "List models installed in the AI sidecar (admin)",
    params(AiModelsQuery),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Admin access required"),
        (status = 503, description = "AI service unavailable"),
    ),
)]
pub async fn get_ai_models(
    State(state): State<AppState>,
    Query(query): Query<AiModelsQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if !state.db_pool.user_admin_check(key_id).await? {
        return Err(AppError::forbidden("Admin access required."));
    }
    let remote_url = query.remote_url.as_deref().filter(|u| !u.trim().is_empty());
    let models = if state.ai_available.is_available() {
        crate::services::ai_client::list_models(remote_url).await.map_err(|e| AppError::internal(&e))?
    } else if let (Some(url), true) = (remote_url, state.ai_available.is_enabled()) {
        // No sidecar: only a remote endpoint's models can be listed, by the API itself.
        crate::services::ai_client::ModelsInfo {
            llm_remote: crate::services::ad_detection_llm::list_remote_models(url).await,
            ..Default::default()
        }
    } else {
        return Err(AppError::service_unavailable("AI service is not available."));
    };

    Ok(Json(serde_json::json!({ "models": models })))
}

/// Trim whitespace and zero-width characters that ride along when a model name is
/// copied from a web page; a trailing space becomes `%20` in the download URL.
fn clean_model_name(value: Option<String>) -> Option<String> {
    let invisible = |c: char| c.is_whitespace() || matches!(c, '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{2060}' | '\u{feff}');
    value.map(|v| v.trim_matches(invisible).to_string()).filter(|v| !v.is_empty())
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct AiPullModelRequest {
    pub kind: String, // "whisper" | "gguf" | "ollama"
    pub model: String,
    pub repo: Option<String>,
    pub filename: Option<String>,
    pub url: Option<String>,
}

#[utoipa::path(
    post,
    path = "/ai_pull_model",
    tag = "settings",
    summary = "Pull a model into the AI sidecar (admin)",
    request_body = AiPullModelRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Admin access required"),
        (status = 503, description = "AI service unavailable"),
    ),
)]
pub async fn ai_pull_model(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AiPullModelRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if !state.db_pool.user_admin_check(key_id).await? {
        return Err(AppError::forbidden("Admin access required."));
    }
    if !state.ai_available.is_available() {
        return Err(AppError::service_unavailable("AI service is not available."));
    }

    let spec = crate::services::ai_client::PullSpec {
        kind: request.kind.trim().to_string(),
        model: clean_model_name(Some(request.model)).unwrap_or_default(),
        repo: clean_model_name(request.repo),
        filename: clean_model_name(request.filename),
        url: clean_model_name(request.url),
    };
    let task_id = state.task_spawner.spawn_pull_model(spec, key_id).await?;

    Ok(Json(serde_json::json!({ "task_id": task_id, "detail": "Model pull started." })))
}

// Request struct for remove_category - matches Python RemoveCategoryData model
#[derive(Deserialize, utoipa::ToSchema)]
pub struct RemoveCategoryData {
    pub podcast_id: i32,
    pub user_id: i32,
    pub category: String,
}

// Remove category from podcast - matches Python api_remove_category endpoint
#[utoipa::path(
    post,
    path = "/remove_category",
    tag = "settings",
    summary = "Remove category",
    request_body = RemoveCategoryData,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn remove_category(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<RemoveCategoryData>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - user can only modify their own podcasts
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    if key_id != request.user_id {
        return Err(AppError::forbidden("You can only modify categories of your own podcasts!"));
    }

    state.db_pool.remove_category(request.podcast_id, request.user_id, &request.category).await?;

    Ok(Json(serde_json::json!({ "detail": "Category removed." })))
}

// Request struct for add_category - matches Python AddCategoryData model
#[derive(Deserialize, utoipa::ToSchema)]
pub struct AddCategoryData {
    pub podcast_id: i32,
    pub user_id: i32,
    pub category: String,
}

// Add category to podcast - matches Python api_add_category endpoint
#[utoipa::path(
    post,
    path = "/add_category",
    tag = "settings",
    summary = "Add category",
    request_body = AddCategoryData,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn add_category(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AddCategoryData>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or user can only modify their own podcasts
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only modify categories of your own podcasts!"));
    }

    let result = state.db_pool.add_category(request.podcast_id, request.user_id, &request.category).await?;

    Ok(Json(serde_json::json!({ "detail": result })))
}

// Get user RSS key - matches Python get_user_rss_key endpoint
#[utoipa::path(
    get,
    path = "/rss_key",
    tag = "settings",
    summary = "Get user rss key",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_user_rss_key(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if key_id == 0 {
        return Err(AppError::forbidden("Invalid API key"));
    }

    let rss_key = state.db_pool.get_user_rss_key(key_id).await?;
    if let Some(key) = rss_key {
        Ok(Json(serde_json::json!({ "rss_key": key })))
    } else {
        Err(AppError::not_found("No RSS key found. Please enable RSS feeds first."))
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct VerifyMfaRequest {
    pub user_id: i32,
    pub mfa_code: String,
}

// Verify MFA code - matches Python verify_mfa endpoint
#[utoipa::path(
    post,
    path = "/verify_mfa",
    tag = "settings",
    summary = "Verify mfa",
    request_body = VerifyMfaRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn verify_mfa(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<VerifyMfaRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization
    if !check_user_access(&state, &api_key, request.user_id).await? {
        return Err(AppError::forbidden("You can only verify your own login code!"));
    }

    // Get the stored MFA secret
    let secret = state.db_pool.get_mfa_secret(request.user_id).await?;
    
    if let Some(secret_str) = secret {
        // Verify the TOTP code
        let totp = crate::database::build_totp(&secret_str, "login")?;
        
        let is_valid = totp.check_current(&request.mfa_code).is_some();
        
        Ok(Json(serde_json::json!({ "verified": is_valid })))
    } else {
        Ok(Json(serde_json::json!({ "verified": false })))
    }
}

// Scheduled backup management
#[derive(Deserialize, utoipa::ToSchema)]
pub struct ScheduleBackupRequest {
    pub user_id: i32,
    pub cron_schedule: String, // With seconds, e.g. "0 0 2 * * *" for daily at 2 AM
    pub enabled: bool,
    // Number of scheduled backups to keep; None/0 = keep all
    #[serde(default)]
    pub retention_count: Option<i32>,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct DeleteBackupFileRequest {
    pub backup_filename: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct GetScheduledBackupRequest {
    pub user_id: i32,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct ListBackupFilesRequest {}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct RestoreBackupFileRequest {
    pub backup_filename: String,
}

// Schedule automatic backup - admin only
#[utoipa::path(
    post,
    path = "/schedule_backup",
    tag = "settings",
    summary = "Schedule backup",
    request_body = ScheduleBackupRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn schedule_backup(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<ScheduleBackupRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check if user is admin
    let requesting_user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_admin = state.db_pool.user_admin_check(requesting_user_id).await?;
    
    if !is_admin {
        return Err(AppError::forbidden("Admin access required"));
    }

    // Validate cron expression using tokio-cron-scheduler
    use tokio_cron_scheduler::Job;
    if let Err(_) = Job::new(&request.cron_schedule, |_uuid, _lock| {}) {
        return Err(AppError::bad_request("Invalid cron schedule format"));
    }

    // Store the schedule in database
    state.db_pool.set_scheduled_backup(request.user_id, &request.cron_schedule, request.enabled, request.retention_count).await?;

    Ok(Json(serde_json::json!({
        "detail": "Backup schedule updated successfully",
        "schedule": request.cron_schedule,
        "enabled": request.enabled,
        "retention_count": request.retention_count
    })))
}

// Get scheduled backup settings - admin only
#[utoipa::path(
    post,
    path = "/get_scheduled_backup",
    tag = "settings",
    summary = "Get scheduled backup",
    request_body = GetScheduledBackupRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_scheduled_backup(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<GetScheduledBackupRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check if user is admin
    let requesting_user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_admin = state.db_pool.user_admin_check(requesting_user_id).await?;
    
    if !is_admin {
        return Err(AppError::forbidden("Admin access required"));
    }

    let schedule_info = state.db_pool.get_scheduled_backup(request.user_id).await?;
    
    Ok(Json(serde_json::json!(schedule_info)))
}

// List backup files in mounted backup directory - admin only
#[utoipa::path(
    post,
    path = "/list_backup_files",
    tag = "settings",
    summary = "List backup files",
    request_body = ListBackupFilesRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn list_backup_files(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(_request): Json<ListBackupFilesRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check if user is admin
    let requesting_user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_admin = state.db_pool.user_admin_check(requesting_user_id).await?;
    
    if !is_admin {
        return Err(AppError::forbidden("Admin access required"));
    }

    use std::fs;
    
    let backup_dir = crate::paths::backups_dir();
    let backup_files = match fs::read_dir(&backup_dir) {
        Ok(entries) => {
            let mut files = Vec::new();
            for entry in entries {
                if let Ok(entry) = entry {
                    let path = entry.path();
                    if path.is_file() && path.extension().map_or(false, |ext| ext == "sql") {
                        if let Some(filename) = path.file_name().and_then(|n| n.to_str()) {
                            let metadata = entry.metadata().ok();
                            let size = metadata.as_ref().map(|m| m.len()).unwrap_or(0);
                            let modified = metadata.as_ref()
                                .and_then(|m| m.modified().ok())
                                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                                .map(|d| d.as_secs())
                                .unwrap_or(0);
                            
                            files.push(serde_json::json!({
                                "filename": filename,
                                "size": size,
                                "modified": modified
                            }));
                        }
                    }
                }
            }
            files.sort_by(|a, b| {
                let a_modified = a["modified"].as_u64().unwrap_or(0);
                let b_modified = b["modified"].as_u64().unwrap_or(0);
                b_modified.cmp(&a_modified) // Sort by modified date desc (newest first)
            });
            files
        }
        // No backup volume mounted yet: nothing to list, but the page still needs database_type.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(_) => {
            return Err(AppError::internal("Failed to read backup directory"));
        }
    };

    // SQLite backups need no database password, so the settings page can leave it out.
    let database_type = match &state.db_pool {
        crate::database::DatabasePool::Postgres(_) => "postgresql",
        crate::database::DatabasePool::MySQL(_) => "mysql",
        crate::database::DatabasePool::Sqlite(_) => "sqlite",
    };
    Ok(Json(serde_json::json!({
        "backup_files": backup_files,
        "database_type": database_type
    })))
}

// Restore from backup file in mounted directory - admin only
#[utoipa::path(
    post,
    path = "/restore_backup_file",
    tag = "settings",
    summary = "Restore from backup file",
    request_body = RestoreBackupFileRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn restore_from_backup_file(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<RestoreBackupFileRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check if user is admin
    let requesting_user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_admin = state.db_pool.user_admin_check(requesting_user_id).await?;
    
    if !is_admin {
        return Err(AppError::forbidden("Admin access required"));
    }

    // Validate filename to prevent path traversal
    let backup_filename = request.backup_filename.clone();
    if backup_filename.contains("..") || backup_filename.contains("/") || !backup_filename.ends_with(".sql") {
        return Err(AppError::bad_request("Invalid backup filename"));
    }

    let backup_path = format!("{}/{}", crate::paths::backups_dir(), backup_filename);

    // Check if file exists
    if !std::path::Path::new(&backup_path).exists() {
        return Err(AppError::not_found("Backup file not found"));
    }

    // Refuse to start a second restore while one is already running.
    let restore_guard = RestoreGuard::try_acquire(&state.restore_in_progress)
        .ok_or_else(|| AppError::conflict("A restore is already in progress"))?;

    // Clone for the async closure
    let backup_filename_for_closure = backup_filename.clone();
    let db_pool = state.db_pool.clone();
    let merged = state.merged_episodes.clone();
    let plugin_state = state.clone();

    // Spawn restoration task
    let task_id = state.task_spawner.spawn_progress_task(
        "restore_from_backup_file".to_string(),
        requesting_user_id,
        move |reporter| {
            let backup_path = backup_path.clone();
            let backup_filename = backup_filename_for_closure;
            let db_pool = db_pool.clone();
            let merged = merged.clone();
            let plugin_state = plugin_state.clone();
            async move {
                // Must live inside the future: it's only captured if used here, and it has
                // to stay held until the restore ends.
                let _restore_guard = restore_guard;
                reporter.update_progress(10.0, Some("Starting restoration from backup file...".to_string())).await?;
                reporter.update_progress(50.0, Some("Restoring database...".to_string())).await?;

                // Clears existing data, then streams the dump into psql/mysql.
                let result = db_pool.restore_server_data_from_path(std::path::Path::new(&backup_path)).await;
                merged.reset();
                crate::services::plugins::recheck(&plugin_state).await;
                result?;

                reporter.update_progress(100.0, Some("Restoration completed successfully".to_string())).await?;

                Ok(serde_json::json!({
                    "status": "Restoration completed successfully",
                    "backup_file": backup_filename
                }))
            }
        }
    ).await?;

    Ok(Json(serde_json::json!({
        "detail": "Restoration started",
        "task_id": task_id
    })))
}

// Delete a backup file from the mounted backup directory - admin only
#[utoipa::path(
    post,
    path = "/delete_backup_file",
    tag = "settings",
    summary = "Delete backup file",
    request_body = DeleteBackupFileRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn delete_backup_file(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<DeleteBackupFileRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check if user is admin
    let requesting_user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_admin = state.db_pool.user_admin_check(requesting_user_id).await?;

    if !is_admin {
        return Err(AppError::forbidden("Admin access required"));
    }

    // Validate filename to prevent path traversal
    let backup_filename = request.backup_filename.clone();
    if backup_filename.contains("..") || backup_filename.contains('/') || !backup_filename.ends_with(".sql") {
        return Err(AppError::bad_request("Invalid backup filename"));
    }

    let backup_path = format!("{}/{}", crate::paths::backups_dir(), backup_filename);

    if !std::path::Path::new(&backup_path).exists() {
        return Err(AppError::not_found("Backup file not found"));
    }

    std::fs::remove_file(&backup_path)
        .map_err(|e| AppError::internal(&format!("Failed to delete backup file: {}", e)))?;

    Ok(Json(serde_json::json!({
        "detail": "Backup file deleted",
        "filename": backup_filename
    })))
}

// Request struct for manual backup to directory
#[derive(Deserialize, utoipa::ToSchema)]
pub struct ManualBackupRequest {}

// Manual backup to directory - admin only
#[utoipa::path(
    post,
    path = "/manual_backup_to_directory",
    tag = "settings",
    summary = "Manual backup to directory",
    request_body = ManualBackupRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn manual_backup_to_directory(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(_request): Json<ManualBackupRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check if user is admin
    let requesting_user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_admin = state.db_pool.user_admin_check(requesting_user_id).await?;
    
    if !is_admin {
        return Err(AppError::forbidden("Admin access required"));
    }

    // Generate filename with timestamp
    let timestamp = chrono::Utc::now().format("%Y%m%d_%H%M%S");
    let backup_filename = format!("manual_backup_{}.sql", timestamp);
    let backup_path = format!("{}/{}", crate::paths::backups_dir(), backup_filename);

    // Ensure backup directory exists
    if let Err(e) = std::fs::create_dir_all(crate::paths::backups_dir()) {
        return Err(AppError::internal(&format!("Failed to create backup directory: {}", e)));
    }
    // Ownership is handled by running the process as PUID:PGID (see startup.sh); no chown needed.

    // Clone for the async closure
    let backup_filename_for_closure = backup_filename.clone();
    let db_pool = state.db_pool.clone();

    // Spawn backup task
    let task_id = state.task_spawner.spawn_progress_task(
        "manual_backup_to_directory".to_string(),
        requesting_user_id,
        move |reporter| {
            let backup_path = backup_path.clone();
            let backup_filename = backup_filename_for_closure;
            let db_pool = db_pool.clone();
            async move {
                reporter.update_progress(10.0, Some("Starting manual backup...".to_string())).await?;
                
                if let Some(result) = db_pool.sqlite_backup_to(std::path::Path::new(&backup_path)).await {
                    result?;
                } else {
                    // Get database credentials from environment
                    let db_type = std::env::var("DB_TYPE").unwrap_or_else(|_| "postgresql".to_string());
                    let db_host = std::env::var("DB_HOST").unwrap_or_else(|_| "localhost".to_string());
                    let db_name = std::env::var("DB_NAME").unwrap_or_else(|_| "pinepods_database".to_string());
                    let db_password = std::env::var("DB_PASSWORD")
                        .map_err(|_| AppError::internal("Database password not found in environment"))?;
                
                    reporter.update_progress(30.0, Some("Creating database backup...".to_string())).await?;
                
                    // Use appropriate backup command based on database type
                    let output = if db_type.to_lowercase().contains("mysql") || db_type.to_lowercase().contains("mariadb") {
                        let db_port = std::env::var("DB_PORT").unwrap_or_else(|_| "3306".to_string());
                        let db_user = std::env::var("DB_USER").unwrap_or_else(|_| "root".to_string());
                    
                        tokio::process::Command::new("mysqldump")
                            .args(&[
                                "-h", &db_host,
                                "-P", &db_port,
                                "-u", &db_user,
                                &format!("-p{}", db_password),
                                "--single-transaction",
                                "--routines",
                                "--triggers",
                                "--ssl-verify-server-cert=0",
                                // Transient login-token tables: excluded for security and to avoid
                                // cross-version schema drift on restore.
                                &format!("--ignore-table={}.Sessions", db_name),
                                &format!("--ignore-table={}.GpodderSessions", db_name),
                                "--result-file", &backup_path,
                                &db_name
                            ])
                            .output()
                            .await
                            .map_err(|e| AppError::internal(&format!("Failed to execute mysqldump: {}", e)))?
                    } else {
                        // PostgreSQL
                        let db_port = std::env::var("DB_PORT").unwrap_or_else(|_| "5432".to_string());
                        let db_user = std::env::var("DB_USER").unwrap_or_else(|_| "postgres".to_string());
                    
                        tokio::process::Command::new("pg_dump")
                            .env("PGPASSWORD", db_password)
                            .args(&[
                                "-h", &db_host,
                                "-p", &db_port,
                                "-U", &db_user,
                                "-d", &db_name,
                                "--clean",
                                "--if-exists",
                                "--no-owner",
                                "--no-privileges",
                                // Transient login-token tables: excluded for security and to avoid
                                // cross-version schema drift on restore.
                                "--exclude-table-data=public.\"Sessions\"",
                                "--exclude-table-data=public.\"GpodderSessions\"",
                                "-f", &backup_path
                            ])
                            .output()
                            .await
                            .map_err(|e| AppError::internal(&format!("Failed to execute pg_dump: {}", e)))?
                    };

                    if !output.status.success() {
                        let error_msg = String::from_utf8_lossy(&output.stderr);
                        return Err(AppError::internal(&format!("Backup failed: {}", error_msg)));
                    }
                }

                reporter.update_progress(90.0, Some("Finalizing backup...".to_string())).await?;
                // Ownership is handled by running the process as PUID:PGID (see startup.sh); no chown needed.

                // Check if backup file was created and get its size
                let backup_info = match std::fs::metadata(&backup_path) {
                    Ok(metadata) => serde_json::json!({
                        "filename": backup_filename,
                        "size": metadata.len(),
                        "path": backup_path
                    }),
                    Err(_) => {
                        return Err(AppError::internal("Backup file was not created"));
                    }
                };

                reporter.update_progress(100.0, Some("Manual backup completed successfully".to_string())).await?;
                
                Ok(serde_json::json!({
                    "status": "Manual backup completed successfully",
                    "backup_info": backup_info
                }))
            }
        }
    ).await?;

    Ok(Json(serde_json::json!({
        "detail": "Manual backup started",
        "task_id": task_id,
        "filename": backup_filename
    })))
}

// Request for getting podcasts with podcast_index_id = 0
#[derive(Deserialize, utoipa::ToSchema)]
pub struct GetUnmatchedPodcastsRequest {
    pub user_id: i32,
}

// Get podcasts that have podcast_index_id = 0 (imported via OPML without podcast index match)
#[utoipa::path(
    post,
    path = "/get_unmatched_podcasts",
    tag = "settings",
    summary = "Get unmatched podcasts",
    request_body = GetUnmatchedPodcastsRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_unmatched_podcasts(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<GetUnmatchedPodcastsRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check if it's web key or user's own key
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    if key_id == request.user_id || is_web_key {
        let podcasts = state.db_pool.get_unmatched_podcasts(request.user_id).await?;
        Ok(Json(serde_json::json!({"podcasts": podcasts})))
    } else {
        Err(AppError::forbidden("You can only access your own podcasts"))
    }
}

// Request for updating podcast index ID
#[derive(Deserialize, utoipa::ToSchema)]
pub struct UpdatePodcastIndexIdRequest {
    pub user_id: i32,
    pub podcast_id: i32,
    pub podcast_index_id: i32,
}

// Update a podcast's podcast_index_id
#[utoipa::path(
    post,
    path = "/update_podcast_index_id",
    tag = "settings",
    summary = "Update podcast index id",
    request_body = UpdatePodcastIndexIdRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn update_podcast_index_id(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<UpdatePodcastIndexIdRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check if it's web key or user's own key
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    if key_id == request.user_id || is_web_key {
        state.db_pool.update_podcast_index_id(
            request.user_id,
            request.podcast_id,
            request.podcast_index_id
        ).await?;
        
        Ok(Json(serde_json::json!({
            "detail": "Podcast index ID updated successfully"
        })))
    } else {
        Err(AppError::forbidden("You can only update your own podcasts"))
    }
}

// Request for ignoring a podcast index ID
#[derive(Deserialize, utoipa::ToSchema)]
pub struct IgnorePodcastIndexIdRequest {
    pub user_id: i32,
    pub podcast_id: i32,
    pub ignore: bool,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct GetIgnoredPodcastsRequest {
    pub user_id: i32,
}

// Ignore/unignore a podcast's index ID requirement
#[utoipa::path(
    post,
    path = "/ignore_podcast_index_id",
    tag = "settings",
    summary = "Ignore podcast index id",
    request_body = IgnorePodcastIndexIdRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn ignore_podcast_index_id(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<IgnorePodcastIndexIdRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check if it's web key or user's own key
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    if key_id == request.user_id || is_web_key {
        state.db_pool.ignore_podcast_index_id(
            request.user_id,
            request.podcast_id,
            request.ignore
        ).await?;
        
        let action = if request.ignore { "ignored" } else { "unignored" };
        Ok(Json(serde_json::json!({
            "detail": format!("Podcast index ID requirement {}", action)
        })))
    } else {
        Err(AppError::forbidden("You can only update your own podcasts"))
    }
}

// Get podcasts that are ignored from podcast index matching
#[utoipa::path(
    post,
    path = "/get_ignored_podcasts",
    tag = "settings",
    summary = "Get ignored podcasts",
    request_body = GetIgnoredPodcastsRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_ignored_podcasts(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(request): Json<GetIgnoredPodcastsRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check if it's web key or user's own key
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;

    if key_id == request.user_id || is_web_key {
        let podcasts = state.db_pool.get_ignored_podcasts(request.user_id).await?;
        
        Ok(Json(serde_json::json!({
            "podcasts": podcasts
        })))
    } else {
        Err(AppError::forbidden("You can only view your own podcasts"))
    }
}

// Get user's language preference
#[utoipa::path(
    get,
    path = "/get_user_language",
    tag = "settings",
    summary = "Get user language",
    params(("user_id" = i32, Query)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = UserLanguageResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_user_language(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<UserLanguageResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    
    let user_id: i32 = params
        .get("user_id")
        .ok_or_else(|| AppError::bad_request("Missing user_id parameter"))?
        .parse()
        .map_err(|_| AppError::bad_request("Invalid user_id format"))?;
    
    crate::handlers::require_user_access(&state, &api_key, user_id).await?;
    
    let language = state.db_pool.get_user_language(user_id).await?;
    
    Ok(Json(UserLanguageResponse { language }))
}

// Update user's language preference
#[utoipa::path(
    put,
    path = "/update_user_language",
    tag = "settings",
    summary = "Update user language",
    request_body = crate::models::LanguageUpdateRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn update_user_language(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<LanguageUpdateRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    
    crate::handlers::require_user_access(&state, &api_key, request.user_id).await?;
    
    let success = state.db_pool.update_user_language(request.user_id, &request.language).await?;
    
    if success {
        Ok(Json(serde_json::json!({
            "success": true,
            "language": request.language
        })))
    } else {
        Err(AppError::not_found("User not found"))
    }
}

// Get available languages by scanning translation files
#[utoipa::path(
    get,
    path = "/get_available_languages",
    tag = "settings",
    summary = "Get available languages",
    responses(
        (status = 200, description = "Success", body = AvailableLanguagesResponse),
    ),
)]
pub async fn get_available_languages() -> Result<Json<AvailableLanguagesResponse>, AppError> {
    let translations_dir = crate::paths::translations_dir();
    let translations_dir = std::path::Path::new(&translations_dir);
    
    let mut languages = Vec::new();
    
    if let Ok(entries) = std::fs::read_dir(translations_dir) {
        for entry in entries.flatten() {
            if let Some(file_name) = entry.file_name().to_str() {
                if file_name.ends_with(".json") {
                    let lang_code = file_name.strip_suffix(".json").unwrap_or("");
                    
                    // Map language codes to human-readable names
                    let lang_name = match lang_code {
                        "en" => "English",
                        "ar" => "العربية",
                        "be" => "Беларуская",
                        "bg" => "Български",
                        "bn" => "বাংলা",
                        "ca" => "Català",
                        "cs" => "Čeština",
                        "da" => "Dansk",
                        "de" => "Deutsch",
                        "es" => "Español",
                        "et" => "Eesti",
                        "eu" => "Euskera",
                        "fa" => "فارسی",
                        "fi" => "Suomi",
                        "fr" => "Français",
                        "gu" => "ગુજરાતી",
                        "he" => "עברית",
                        "hi" => "हिन्दी",
                        "hr" => "Hrvatski",
                        "hu" => "Magyar",
                        "it" => "Italiano",
                        "ja" => "日本語",
                        "ko" => "한국어",
                        "lt" => "Lietuvių",
                        "nb" => "Norsk Bokmål",
                        "nl" => "Nederlands",
                        "pl" => "Polski",
                        "pt" => "Português",
                        "pt-BR" => "Português (Brasil)",
                        "ro" => "Română",
                        "ru" => "Русский",
                        "sk" => "Slovenčina",
                        "sl" => "Slovenščina",
                        "sv" => "Svenska",
                        "tr" => "Türkçe",
                        "uk" => "Українська",
                        "vi" => "Tiếng Việt",
                        "zh" => "中文",
                        "zh-Hans" => "中文 (简体)",
                        "zh-Hant" => "中文 (繁體)",
                        "test" => "Test Language",
                        _ => lang_code, // Fallback to code if name not mapped
                    };
                    
                    // Validate that the translation file contains valid JSON
                    if let Ok(content) = std::fs::read_to_string(entry.path()) {
                        if serde_json::from_str::<serde_json::Value>(&content).is_ok() {
                            languages.push(AvailableLanguage {
                                code: lang_code.to_string(),
                                name: lang_name.to_string(),
                            });
                        }
                    }
                }
            }
        }
    }
    
    // Sort by language code for consistent ordering
    languages.sort_by(|a, b| a.code.cmp(&b.code));
    
    // Ensure English is always first if present
    if let Some(en_index) = languages.iter().position(|l| l.code == "en") {
        if en_index != 0 {
            let en_lang = languages.remove(en_index);
            languages.insert(0, en_lang);
        }
    }
    
    Ok(Json(AvailableLanguagesResponse { languages }))
}

// Get server default language (no authentication required)
#[utoipa::path(
    get,
    path = "/get_server_default_language",
    tag = "settings",
    summary = "Get server default language",
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
    ),
)]
pub async fn get_server_default_language() -> Result<Json<serde_json::Value>, AppError> {
    // Get default language from environment variable, fallback to 'en'
    let default_language = std::env::var("DEFAULT_LANGUAGE").unwrap_or_else(|_| "en".to_string());
    
    // Validate language code (basic validation)
    let default_language = if default_language.len() > 10 || default_language.is_empty() {
        "en"
    } else {
        &default_language
    };
    
    Ok(Json(serde_json::json!({
        "default_language": default_language
    })))
}

// Request struct for set_global_podcast_cover_preference - matches playback speed pattern
#[derive(Deserialize, utoipa::ToSchema)]
pub struct SetGlobalPodcastCoverPreference {
    pub user_id: i32,
    pub use_podcast_covers: bool,
    pub podcast_id: Option<i32>,
}

// Set global podcast cover preference - matches Python api_set_global_podcast_cover_preference function
#[utoipa::path(
    post,
    path = "/user/set_global_podcast_cover_preference",
    tag = "settings",
    summary = "Set global podcast cover preference",
    request_body = SetGlobalPodcastCoverPreference,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn set_global_podcast_cover_preference(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SetGlobalPodcastCoverPreference>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or user can only set their own preference
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only modify your own settings."));
    }

    // If podcast_id is provided, set per-podcast preference; otherwise set global preference
    if let Some(podcast_id) = request.podcast_id {
        state.db_pool.set_podcast_cover_preference(request.user_id, podcast_id, request.use_podcast_covers).await?;
        Ok(Json(serde_json::json!({ "detail": "Podcast cover preference updated." })))
    } else {
        state.db_pool.set_global_podcast_cover_preference(request.user_id, request.use_podcast_covers).await?;
        Ok(Json(serde_json::json!({ "detail": "Global podcast cover preference updated." })))
    }
}

// Request struct for set_podcast_cover_preference - matches podcast playback speed pattern
#[derive(Deserialize, utoipa::ToSchema)]
pub struct SetPodcastCoverPreference {
    pub user_id: i32,
    pub podcast_id: i32,
    pub use_podcast_covers: bool,
}

// Set podcast cover preference - matches Python api_set_podcast_cover_preference function
#[utoipa::path(
    post,
    path = "/podcast/set_cover_preference",
    tag = "settings",
    summary = "Set podcast cover preference",
    request_body = SetPodcastCoverPreference,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn set_podcast_cover_preference(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<SetPodcastCoverPreference>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or user can only modify their own podcasts
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only modify your own podcasts."));
    }

    state.db_pool.set_podcast_cover_preference(request.user_id, request.podcast_id, request.use_podcast_covers).await?;

    Ok(Json(serde_json::json!({ "detail": "Podcast cover preference updated." })))
}

// Request struct for clear_podcast_cover_preference - matches clear playback speed pattern
#[derive(Deserialize, utoipa::ToSchema)]
pub struct ClearPodcastCoverPreference {
    pub user_id: i32,
    pub podcast_id: i32,
}

// Clear podcast cover preference - matches Python api_clear_podcast_cover_preference function
#[utoipa::path(
    post,
    path = "/podcast/clear_cover_preference",
    tag = "settings",
    summary = "Clear podcast cover preference",
    request_body = ClearPodcastCoverPreference,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn clear_podcast_cover_preference(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<ClearPodcastCoverPreference>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    // Check authorization - web key or user can only modify their own podcasts
    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only modify your own podcasts."));
    }

    state.db_pool.clear_podcast_cover_preference(request.user_id, request.podcast_id).await?;

    Ok(Json(serde_json::json!({ "detail": "Podcast cover preference cleared." })))
}

// Get global podcast cover preference
#[utoipa::path(
    get,
    path = "/user/get_podcast_cover_preference",
    tag = "settings",
    summary = "Get global podcast cover preference",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_global_podcast_cover_preference(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;
    
    let user_id: i32 = params
        .get("user_id")
        .ok_or_else(|| AppError::bad_request("Missing user_id parameter"))?
        .parse()
        .map_err(|_| AppError::bad_request("Invalid user_id format"))?;
        
    // Check authorization - users can only access their own settings
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if user_id_from_api_key != user_id {
        return Err(AppError::forbidden("You can only access your own settings."));
    }

    // If podcast_id is provided, get per-podcast preference; otherwise get global preference
    let use_podcast_covers = if let Some(podcast_id_str) = params.get("podcast_id") {
        let podcast_id: i32 = podcast_id_str
            .parse()
            .map_err(|_| AppError::bad_request("Invalid podcast_id format"))?;
            
        let per_podcast_preference = state.db_pool.get_podcast_cover_preference(user_id, podcast_id).await?;
        
        // If no per-podcast preference is set, fall back to global preference
        match per_podcast_preference {
            Some(preference) => preference,
            None => state.db_pool.get_global_podcast_cover_preference(user_id).await?,
        }
    } else {
        state.db_pool.get_global_podcast_cover_preference(user_id).await?
    };

    Ok(Json(serde_json::json!({
        "use_podcast_covers": use_podcast_covers
    })))
}

// Get all shared links for the authenticated user
#[utoipa::path(
    get,
    path = "/get_user_shared_links/{user_id}",
    tag = "settings",
    summary = "Get user shared links",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_user_shared_links(
    State(state): State<AppState>,
    Path(user_id): Path<i32>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    if user_id_from_api_key != user_id {
        return Err(AppError::forbidden("You can only access your own shared links."));
    }

    let links = state.db_pool.get_user_shared_episodes(user_id).await?;
    Ok(Json(serde_json::json!({ "shared_links": links })))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct DeleteSharedLinkRequest {
    pub share_code: String,
}

// Delete a shared link owned by the authenticated user
#[utoipa::path(
    delete,
    path = "/delete_shared_link",
    tag = "settings",
    summary = "Delete shared link",
    request_body = DeleteSharedLinkRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn delete_shared_link(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<DeleteSharedLinkRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let deleted = state.db_pool.delete_user_shared_episode(&request.share_code, user_id).await?;

    if deleted {
        Ok(Json(serde_json::json!({ "detail": "Shared link deleted." })))
    } else {
        Err(AppError::not_found("Shared link not found or not owned by you."))
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct ExtendSharedLinkRequest {
    pub share_code: String,
    pub days: i64,
}

// Extend the expiry of a shared link owned by the authenticated user
#[utoipa::path(
    put,
    path = "/extend_shared_link",
    tag = "settings",
    summary = "Extend shared link",
    request_body = ExtendSharedLinkRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn extend_shared_link(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<ExtendSharedLinkRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    if request.days < 1 || request.days > 365 {
        return Err(AppError::bad_request("Days must be between 1 and 365."));
    }

    let user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let extended = state.db_pool.extend_user_shared_episode(&request.share_code, user_id, request.days).await?;

    if extended {
        Ok(Json(serde_json::json!({ "detail": "Shared link extended." })))
    } else {
        Err(AppError::not_found("Shared link not found or not owned by you."))
    }
}

#[utoipa::path(
    get,
    path = "/user/custom_themes/{user_id}",
    tag = "settings",
    summary = "Get custom themes",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_custom_themes(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(user_id): Path<i32>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != user_id && !is_web_key {
        return Err(AppError::forbidden("You can only view your own custom themes!"));
    }

    let themes = state.db_pool.get_custom_themes(user_id).await?;
    Ok(Json(serde_json::json!({ "themes": themes })))
}

#[utoipa::path(
    post,
    path = "/user/custom_themes",
    tag = "settings",
    summary = "Create custom theme",
    request_body = crate::models::CreateCustomThemeRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn create_custom_theme(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<crate::models::CreateCustomThemeRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only create themes for yourself!"));
    }

    let theme = state.db_pool.create_custom_theme(request.user_id, &request).await?;
    Ok(Json(serde_json::json!({ "theme": theme })))
}

#[utoipa::path(
    delete,
    path = "/user/custom_themes",
    tag = "settings",
    summary = "Delete custom theme",
    request_body = crate::models::DeleteCustomThemeRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn delete_custom_theme(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<crate::models::DeleteCustomThemeRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    require_valid_api_key(&state, &api_key).await?;

    let key_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    let is_web_key = state.db_pool.is_web_key(&api_key).await?;

    if key_id != request.user_id && !is_web_key {
        return Err(AppError::forbidden("You can only delete your own custom themes!"));
    }

    state.db_pool.delete_custom_theme(request.theme_id, request.user_id).await?;
    Ok(Json(serde_json::json!({ "message": "Custom theme deleted successfully" })))
}


#[cfg(test)]
mod backup_error_tests {
    use super::*;

    #[test]
    fn wrong_password_is_a_bad_request() {
        let pg = "pg_dump: last built-in OID is 16383\npg_dump: error: connection to server at \"db\" (172.18.0.2), port 5432 failed: FATAL:  password authentication failed for user \"postgres\"\n";
        let my = "mysqldump: Got error: 1045: \"Access denied for user 'root'@'172.18.0.3' (using password: YES)\" when trying to connect\n";
        for stderr in [pg, my] {
            let err = backup_failure_error(false, stderr);
            assert!(matches!(err, AppError::BadRequest(ref m) if m == "Incorrect database password"), "{err:?}");
        }
    }

    #[test]
    fn other_failures_report_the_error_line() {
        let stderr = "pg_dump: reading extensions\npg_dump: error: connection to server at \"db\", port 5432 failed: Connection refused\npg_dump: detail: Is the server running?\n";
        let err = backup_failure_error(false, stderr);
        assert!(matches!(err, AppError::Internal(ref m) if m.contains("Connection refused")), "{err:?}");
        assert!(matches!(backup_failure_error(true, ""), AppError::Internal(ref m) if m.contains("no output")));
    }
}

#[cfg(test)]
mod model_name_tests {
    use super::clean_model_name;

    #[test]
    fn copied_model_names_lose_stray_whitespace() {
        assert_eq!(clean_model_name(Some("whisper-small-q4_0.gguf ".into())).as_deref(), Some("whisper-small-q4_0.gguf"));
        assert_eq!(clean_model_name(Some("\u{a0}oxide-lab/whisper-small-GGUF\u{200b}".into())).as_deref(), Some("oxide-lab/whisper-small-GGUF"));
        assert_eq!(clean_model_name(Some("  ".into())), None);
        assert_eq!(clean_model_name(None), None);
    }
}
