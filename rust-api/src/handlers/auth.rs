use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    response::{Json, Html, IntoResponse},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use base64::{Engine as _, engine::general_purpose::STANDARD};

use crate::{
    error::{AppError, AppResult},
    handlers::{extract_api_key, check_user_or_admin_access},
    AppState,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::{debug, error};


// Global storage for password-verified sessions pending MFA
// Key: session_token, Value: (user_id, timestamp)
lazy_static::lazy_static! {
    static ref PENDING_MFA_SESSIONS: Arc<Mutex<HashMap<String, (i32, u64)>>> =
        Arc::new(Mutex::new(HashMap::new()));
}

/// Enforce a Redis-backed rate limit; returns 429 when the bucket is exceeded.
/// Fails open if the cache is unavailable (availability over strictness for self-hosting).
async fn enforce_rate_limit(
    state: &AppState,
    bucket: &str,
    limit: u32,
    window_seconds: u64,
) -> AppResult<()> {
    match state
        .redis_client
        .check_rate_limit(bucket, limit, window_seconds)
        .await
    {
        Ok(true) => Ok(()),
        Ok(false) => Err(AppError::too_many_requests(
            "Too many attempts. Please wait a moment and try again.",
        )),
        Err(e) => {
            tracing::warn!("Rate limit check failed (allowing request): {}", e);
            Ok(())
        }
    }
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct LoginResponse {
    status: String,
    retrieved_key: Option<String>,
    mfa_required: Option<bool>,
    user_id: Option<i32>,
    mfa_session_token: Option<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct VerifyKeyResponse {
    status: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct GetUserResponse {
    status: String,
    retrieved_id: i32,
}

#[derive(Serialize, utoipa::ToSchema)]
#[allow(non_snake_case)]
pub struct UserDetails {
    pub UserID: i32,
    pub Fullname: Option<String>,
    pub Username: Option<String>,
    pub Email: Option<String>,
    /// Always null: the password hash is never sent to clients. Kept for response compatibility.
    pub Hashed_PW: Option<String>,
    /// Always null; kept for response compatibility.
    pub Salt: Option<String>,
    /// Whether the clients show the user's Gravatar. Off by default.
    pub UseGravatar: bool,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct SelfServiceStatusResponse {
    pub status: bool,
    pub first_admin_created: bool,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct PublicOidcProvidersResponse {
    pub providers: Vec<PublicOidcProviderResponse>,
    pub disable_standard_login: bool,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct PublicOidcProviderResponse {
    pub provider_id: i32,
    pub provider_name: String,
    pub client_id: String,
    pub authorization_url: String,
    pub scope: String,
    pub button_color: String,
    pub button_text: String,
    pub button_text_color: String,
    pub icon_svg: Option<String>,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct CreateFirstAdminRequest {
    pub username: String,
    pub password: String,
    pub email: String,
    pub fullname: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct TimeZoneInfo {
    pub user_id: i32,
    pub timezone: String,
    pub hour_pref: i32,
    pub date_format: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct UpdateTimezoneRequest {
    pub user_id: i32,
    pub timezone: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct UpdateDateFormatRequest {
    pub user_id: i32,
    pub date_format: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct UpdateTimeFormatRequest {
    pub user_id: i32,
    pub hour_pref: i32,
}
#[derive(Deserialize, utoipa::ToSchema)]
pub struct UpdateAutoCompleteSecondsRequest {
    pub user_id: i32,
    pub seconds: i32,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct OPMLImportRequest {
    pub podcasts: Vec<String>,
    pub user_id: i32,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct ResetCodeRequest {
    pub email: String,
    pub username: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct ResetCodeResponse {
    pub code_created: bool,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct VerifyAndResetPasswordRequest {
    pub reset_code: String,
    pub email: String,
    pub new_password: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct VerifyAndResetPasswordResponse {
    pub message: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct CreateFirstAdminResponse {
    pub message: String,
    pub user_id: i32,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct ConfigResponse {
    pub api_url: String,
    pub proxy_url: String,
    pub proxy_host: String,
    pub proxy_port: String,
    pub proxy_protocol: String,
    pub reverse_proxy: String,
    pub people_url: String,
    /// False with `SEARCH_ENABLED=false`: hide search and Discover; podcasts are added by feed URL.
    pub search_enabled: bool,
    /// False with `PEOPLE_ENABLED=false`: PodPeopleDB is off; people added stay on this server.
    pub people_enabled: bool,
    /// Whether an admin turned plugins on: hide everything about them otherwise.
    pub plugins_enabled: bool,
}

// Extract basic auth credentials from Authorization header
fn extract_basic_auth(headers: &HeaderMap) -> AppResult<(String, String)> {
    let auth_header = headers
        .get("Authorization")
        .ok_or_else(|| AppError::unauthorized("Missing Authorization header"))?
        .to_str()
        .map_err(|_| AppError::unauthorized("Invalid Authorization header"))?;

    if !auth_header.starts_with("Basic ") {
        return Err(AppError::unauthorized("Invalid Authorization scheme"));
    }

    let encoded = &auth_header[6..]; // Remove "Basic " prefix
    let decoded = STANDARD
        .decode(encoded)
        .map_err(|_| AppError::unauthorized("Invalid base64 encoding"))?;
    
    let credentials = String::from_utf8(decoded)
        .map_err(|_| AppError::unauthorized("Invalid UTF-8 in credentials"))?;
    
    let parts: Vec<&str> = credentials.splitn(2, ':').collect();
    if parts.len() != 2 {
        return Err(AppError::unauthorized("Invalid credentials format"));
    }

    Ok((parts[0].to_lowercase(), parts[1].to_string()))
}

// Get API key with basic authentication (username/password)
// Now includes MFA security check - API key only returned after MFA verification if enabled
#[utoipa::path(
    get,
    path = "/get_key",
    tag = "auth",
    summary = "Get key",
    responses(
        (status = 200, description = "Success", body = LoginResponse),
    ),
)]
pub async fn get_key(
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<LoginResponse>, AppError> {
    // Check if standard login is disabled in favor of OIDC-only authentication
    if state.config.oidc.disable_standard_login {
        return Err(AppError::forbidden("Standard username/password login is disabled. Please use OIDC authentication."));
    }

    let (username, password) = extract_basic_auth(&headers)?;

    // Throttle login attempts per account to blunt brute-force / credential stuffing.
    enforce_rate_limit(&state, &format!("login:{}", username.to_lowercase()), 10, 60).await?;

    // Verify password
    let is_valid = state.db_pool.verify_password(&username, &password).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid username or password"));
    }

    // Get user ID from username first
    let user_id = state.db_pool.get_user_id_from_username(&username).await?;
    
    // Check if MFA is enabled for this user - CRITICAL SECURITY CHECK
    let mfa_enabled = state.db_pool.check_mfa_enabled(user_id).await?;
    
    if mfa_enabled {
        // MFA is enabled - create secure session token and DO NOT return API key yet
        // Generate cryptographically secure session token
        use rand::RngExt;
        const CHARSET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
        let mut rng = rand::rng();
        let session_token: String = (0..32)
            .map(|_| {
                let idx = rng.random_range(0..CHARSET.len());
                CHARSET[idx] as char
            })
            .collect();
        
        // Store session with timestamp (expires in 5 minutes)
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        
        {
            let mut sessions = PENDING_MFA_SESSIONS.lock()
                .map_err(|e| AppError::internal(&format!("Failed to lock MFA sessions: {}", e)))?;
            sessions.insert(session_token.clone(), (user_id, timestamp));
        }
        
        // User must complete MFA verification first using this session token
        return Ok(Json(LoginResponse {
            status: "mfa_required".to_string(),
            retrieved_key: None,
            mfa_required: Some(true),
            user_id: Some(user_id),
            mfa_session_token: Some(session_token),
        }));
    }
    
    // MFA not enabled - proceed with normal flow
    let api_key = state.db_pool.create_or_get_api_key(user_id).await?;
    
    Ok(Json(LoginResponse {
        status: "success".to_string(),
        retrieved_key: Some(api_key),
        mfa_required: Some(false),
        user_id: Some(user_id),
        mfa_session_token: None,
    }))
}

// Verify API key validity
#[utoipa::path(
    get,
    path = "/verify_key",
    tag = "auth",
    summary = "Verify api key endpoint",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = VerifyKeyResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn verify_api_key_endpoint(
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<VerifyKeyResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    Ok(Json(VerifyKeyResponse {
        status: "success".to_string(),
    }))
}

// Get user ID from API key
#[utoipa::path(
    get,
    path = "/get_user",
    tag = "auth",
    summary = "Get user",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = GetUserResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_user(
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<GetUserResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    let user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    
    Ok(Json(GetUserResponse {
        status: "success".to_string(),
        retrieved_id: user_id,
    }))
}

// Get user details by user ID
#[utoipa::path(
    get,
    path = "/user_details_id/{user_id}",
    tag = "auth",
    summary = "Get user details by id",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = UserDetails),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_user_details_by_id(
    Path(user_id): Path<i32>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<UserDetails>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    let is_valid = state.db_pool.verify_api_key(&api_key).await?;
    if !is_valid {
        return Err(AppError::unauthorized("Invalid API key"));
    }

    // Check authorization: users can only get their own details, have web key access, or be admin
    if !check_user_or_admin_access(&state, &api_key, user_id).await? {
        return Err(AppError::forbidden("Access denied to user details"));
    }

    // Get user details
    let user_details = state.db_pool.get_user_details_by_id(user_id).await?;
    
    Ok(Json(user_details))
}

// Get self-service status - matches Python api_self_service_status
#[utoipa::path(
    get,
    path = "/self_service_status",
    tag = "auth",
    summary = "Get self service status",
    responses(
        (status = 200, description = "Success", body = SelfServiceStatusResponse),
    ),
)]
pub async fn get_self_service_status(
    State(state): State<AppState>,
) -> Result<Json<SelfServiceStatusResponse>, AppError> {
    let status = state.db_pool.get_self_service_status().await?;

    // A demo signs visitors up through "Try the demo", and never offers to create the admin.
    if state.config.demo.enabled {
        return Ok(Json(SelfServiceStatusResponse { status: false, first_admin_created: true }));
    }

    Ok(Json(SelfServiceStatusResponse {
        status: status.status,
        first_admin_created: status.admin_exists,
    }))
}

// Get public OIDC providers - matches Python api_public_oidc_providers
#[utoipa::path(
    get,
    path = "/public_oidc_providers",
    tag = "auth",
    summary = "Get public oidc providers",
    responses(
        (status = 200, description = "Success", body = PublicOidcProvidersResponse),
    ),
)]
pub async fn get_public_oidc_providers(
    State(state): State<AppState>,
) -> Result<Json<PublicOidcProvidersResponse>, AppError> {
    let providers = state.db_pool.get_public_oidc_providers().await?;
    
    let response_providers: Vec<PublicOidcProviderResponse> = providers
        .into_iter()
        .map(|p| PublicOidcProviderResponse {
            provider_id: p.provider_id,
            provider_name: p.provider_name,
            client_id: p.client_id,
            authorization_url: p.authorization_url,
            scope: p.scope,
            button_color: p.button_color,
            button_text: p.button_text,
            button_text_color: p.button_text_color,
            // Env-configured providers store "" when OIDC_ICON_SVG is unset; an empty icon slot
            // would push the button text off centre.
            icon_svg: p.icon_svg.filter(|s| !s.trim().is_empty()),
        })
        .collect();
    
    Ok(Json(PublicOidcProvidersResponse {
        providers: response_providers,
        disable_standard_login: state.config.oidc.disable_standard_login,
    }))
}

// Create first admin - matches Python create_first_admin
#[utoipa::path(
    post,
    path = "/create_first",
    tag = "auth",
    summary = "Create first admin",
    request_body = CreateFirstAdminRequest,
    responses(
        (status = 200, description = "Success", body = CreateFirstAdminResponse),
    ),
)]
pub async fn create_first_admin(
    State(state): State<AppState>,
    Json(request): Json<CreateFirstAdminRequest>,
) -> Result<Json<CreateFirstAdminResponse>, AppError> {
    // Block first-admin creation while a restore is running. Otherwise the setup UI (which
    // can appear if the DB looks empty mid-restore on a fresh install) could insert a Users
    // row that collides with the restore's data load and rolls the whole restore back.
    if state.restore_in_progress.load(std::sync::atomic::Ordering::SeqCst) {
        return Err(AppError::service_unavailable("A restore is in progress — please wait for it to finish"));
    }

    // Check if admin already exists
    if state.db_pool.check_admin_exists().await? {
        return Err(AppError::forbidden("An admin user already exists"));
    }

    // Add the admin user
    let user_id = state.db_pool.add_admin_user(
        &request.fullname,
        &request.username.to_lowercase(),
        &request.email,
        &request.password, // Password should already be hashed by frontend
    ).await?;
    
    // Add PinePods news feed to admin users (matches Python startup tasks)
    if let Err(e) = state.db_pool.add_news_feed_if_not_added().await {
        error!("Failed to add PinePods news feed during first admin creation: {}", e);
        // Don't fail the admin creation if news feed addition fails
    }
    
    // Create default playlists for the new admin user
    if let Err(e) = state.db_pool.create_missing_default_playlists().await {
        error!("Failed to create default playlists during first admin creation: {}", e);
        // Don't fail the admin creation if playlist creation fails
    }
    
    Ok(Json(CreateFirstAdminResponse {
        message: "Admin user created successfully".to_string(),
        user_id,
    }))
}

// Get configuration - matches Python api_config
#[utoipa::path(
    get,
    path = "/config",
    tag = "auth",
    summary = "Get config",
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = ConfigResponse),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_config(
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<ConfigResponse>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::forbidden("Your API key is either invalid or does not have correct permission"));
    }
    
    // Get configuration from environment variables (same as Python)
    let proxy_host = std::env::var("HOSTNAME").unwrap_or_else(|_| "localhost".to_string());
    let proxy_port = std::env::var("PINEPODS_PORT").unwrap_or_else(|_| "8040".to_string());
    let proxy_protocol = std::env::var("PROXY_PROTOCOL").unwrap_or_else(|_| "http".to_string());
    let reverse_proxy = std::env::var("REVERSE_PROXY").unwrap_or_else(|_| "False".to_string());
    let api_url = crate::config::search_api_url();
    let people_url = crate::config::people_api_url();
    
    // Build proxy URL based on reverse proxy setting
    let proxy_url = if reverse_proxy == "True" {
        format!("{}://{}/mover/?url=", proxy_protocol, proxy_host)
    } else {
        format!("{}://{}:{}/mover/?url=", proxy_protocol, proxy_host, proxy_port)
    };
    
    Ok(Json(ConfigResponse {
        api_url,
        proxy_url,
        proxy_host,
        proxy_port,
        proxy_protocol,
        reverse_proxy,
        people_url,
        search_enabled: state.config.api.search_enabled,
        people_enabled: state.config.api.people_enabled,
        plugins_enabled: crate::services::plugins::enabled(&state).await?,
    }))
}

// First login done - matches Python first_login_done
#[utoipa::path(
    get,
    path = "/first_login_done/{user_id}",
    tag = "auth",
    summary = "First login done",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn first_login_done(
    Path(user_id): Path<i32>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::forbidden("Your API key is either invalid or does not have correct permission"));
    }
    
    // Get user ID from API key for authorization check
    let key_user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    
    // Allow the action if the API key belongs to the user (Python checks this)
    if key_user_id != user_id {
        return Err(AppError::forbidden("You can only run first login for yourself!"));
    }
    
    let first_login_status = state.db_pool.first_login_done(user_id).await?;
    
    Ok(Json(json!({
        "FirstLogin": first_login_status
    })))
}

// NEW SECURE MFA ENDPOINT: Verify MFA code and return API key during login
// CRITICAL SECURITY: This is the second phase of secure MFA authentication flow
// It REQUIRES a valid session token from successful password authentication
#[derive(Deserialize, utoipa::ToSchema)]
pub struct VerifyMfaLoginRequest {
    pub mfa_session_token: String,
    pub mfa_code: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct VerifyMfaLoginResponse {
    pub status: String,
    pub retrieved_key: Option<String>,
    pub verified: bool,
}

// Helper function to clean expired MFA sessions
fn cleanup_expired_mfa_sessions() -> Result<(), AppError> {
    let current_time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    
    let mut sessions = PENDING_MFA_SESSIONS.lock()
        .map_err(|e| AppError::internal(&format!("Failed to lock MFA sessions: {}", e)))?;
    
    sessions.retain(|_, (_, timestamp)| {
        current_time - *timestamp < 300 // Keep sessions newer than 5 minutes
    });
    
    Ok(())
}

// Verify MFA code during login and return API key - SECURE TWO-FACTOR AUTHENTICATION
// CRITICAL: This endpoint REQUIRES a valid session token proving password was verified first
#[utoipa::path(
    post,
    path = "/verify_mfa_and_get_key",
    tag = "auth",
    summary = "Verify mfa and get key",
    request_body = VerifyMfaLoginRequest,
    responses(
        (status = 200, description = "Success", body = VerifyMfaLoginResponse),
    ),
)]
pub async fn verify_mfa_and_get_key(
    State(state): State<AppState>,
    Json(request): Json<VerifyMfaLoginRequest>,
) -> Result<Json<VerifyMfaLoginResponse>, AppError> {
    // Clean up expired sessions first
    cleanup_expired_mfa_sessions()?;

    // Throttle MFA code attempts per pending-login session to prevent TOTP brute force.
    enforce_rate_limit(&state, &format!("mfa:{}", request.mfa_session_token), 5, 60).await?;

    // CRITICAL SECURITY CHECK: Validate session token from password authentication
    let user_id = {
        let mut sessions = PENDING_MFA_SESSIONS.lock()
            .map_err(|e| AppError::internal(&format!("Failed to lock MFA sessions: {}", e)))?;
        
        match sessions.remove(&request.mfa_session_token) {
            Some((user_id, timestamp)) => {
                // Check if session is still valid (5 minutes)
                let current_time = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_secs();
                
                if current_time - timestamp > 300 {
                    return Ok(Json(VerifyMfaLoginResponse {
                        status: "session_expired".to_string(),
                        retrieved_key: None,
                        verified: false,
                    }));
                }
                
                user_id
            }
            None => {
                return Ok(Json(VerifyMfaLoginResponse {
                    status: "invalid_session".to_string(),
                    retrieved_key: None,
                    verified: false,
                }));
            }
        }
    };

    // Each password login mints a new session, so sessions alone don't limit guesses.
    enforce_rate_limit(&state, &format!("mfa_user:{}", user_id), 5, 60).await?;

    // Get MFA secret for user - matches existing verify_mfa function exactly
    let mfa_secret = match state.db_pool.get_mfa_secret(user_id).await? {
        Some(secret) => secret,
        None => {
            return Ok(Json(VerifyMfaLoginResponse {
                status: "no_mfa_secret".to_string(),
                retrieved_key: None,
                verified: false,
            }));
        }
    };

    // Verify MFA code - matches existing verify_mfa function EXACTLY
    let totp = crate::database::build_totp(&mfa_secret, "login")?;

    let verified = totp.check_current(&request.mfa_code).is_some();

    if verified {
        // MFA verification successful - now safe to return API key
        // Session token was consumed above, preventing replay attacks
        let api_key = state.db_pool.create_or_get_api_key(user_id).await?;
        
        Ok(Json(VerifyMfaLoginResponse {
            status: "success".to_string(),
            retrieved_key: Some(api_key),
            verified: true,
        }))
    } else {
        // MFA verification failed
        Ok(Json(VerifyMfaLoginResponse {
            status: "invalid_code".to_string(),
            retrieved_key: None,
            verified: false,
        }))
    }
}

// The fixed theme and the match-system settings. Older apps read only `theme`.
#[utoipa::path(
    get,
    path = "/get_theme/{user_id}",
    tag = "auth",
    summary = "Get theme",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::ThemeSettings),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_theme(
    Path(user_id): Path<i32>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<crate::models::ThemeSettings>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::forbidden("Your API key is either invalid or does not have correct permission"));
    }
    
    // Get user ID from API key for authorization check
    let key_user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    
    // Allow the action if the API key belongs to the user (Python checks this)
    if key_user_id != user_id {
        return Err(AppError::forbidden("You can only get themes for yourself!"));
    }
    
    Ok(Json(state.db_pool.get_theme_settings(user_id).await?))
}

// Setup time info - matches Python setup_timezone_info
#[utoipa::path(
    post,
    path = "/setup_time_info",
    tag = "auth",
    summary = "Setup time info",
    request_body = TimeZoneInfo,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn setup_time_info(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(data): Json<TimeZoneInfo>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::forbidden("Your API key is either invalid or does not have correct permission"));
    }
    
    // Get user ID from API key for authorization check
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    
    // Allow the action if the API key belongs to the user (Python checks this)
    if data.user_id != user_id_from_api_key {
        return Err(AppError::forbidden("You are not authorized to access these user details"));
    }
    
    if data.timezone.parse::<chrono_tz::Tz>().is_err() {
        return Err(AppError::bad_request("Invalid timezone"));
    }

    let success = state.db_pool.setup_timezone_info(
        data.user_id,
        &data.timezone,
        data.hour_pref,
        &data.date_format,
    ).await?;
    
    if success {
        Ok(Json(json!({
            "success": success
        })))
    } else {
        Err(AppError::not_found("User not found"))
    }
}

// User admin check - matches Python api_user_admin_check_route
#[utoipa::path(
    get,
    path = "/user_admin_check/{user_id}",
    tag = "auth",
    summary = "User admin check",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn user_admin_check(
    Path(user_id): Path<i32>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::forbidden("Your API key is either invalid or does not have correct permission"));
    }
    
    // Get user ID from API key for authorization check
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    
    // Allow the action if the API key belongs to the user (Python checks this)
    if user_id != user_id_from_api_key {
        return Err(AppError::forbidden("You are not authorized to check admin status for other users"));
    }
    
    let is_admin = state.db_pool.user_admin_check(user_id).await?;
    
    Ok(Json(json!({
        "is_admin": is_admin
    })))
}

// Import progress - matches Python api_import_progress
#[utoipa::path(
    get,
    path = "/import_progress/{user_id}",
    tag = "auth",
    summary = "Import progress",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn import_progress(
    Path(user_id): Path<i32>,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::forbidden("Invalid API key"));
    }
    
    // Get user ID from API key for authorization check
    let key_user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    
    // Allow the action if the API key belongs to the user
    if key_user_id != user_id {
        return Err(AppError::forbidden("You can only check import progress for yourself!"));
    }
    
    // Get progress from Redis
    let progress_key = format!("import_progress:{}", user_id);
    let progress_data: Option<String> = state.redis_client.get(&progress_key).await?;
    
    if let Some(data) = progress_data {
        let progress: serde_json::Value = serde_json::from_str(&data)?;
        Ok(Json(progress))
    } else {
        // No progress data found - import not running or completed
        Ok(Json(json!({
            "current": 0,
            "total": 0,
            "current_podcast": ""
        })))
    }
}

// Import OPML - matches Python api_import_opml
#[utoipa::path(
    post,
    path = "/import_opml",
    tag = "auth",
    summary = "Import opml",
    request_body = OPMLImportRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn import_opml(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(import_request): Json<OPMLImportRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::forbidden("Invalid API key"));
    }
    
    // Get user ID from API key for authorization check
    let key_user_id = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    
    // Allow the action if the API key belongs to the user (Python checks this)
    if key_user_id != import_request.user_id {
        return Err(AppError::forbidden("You can only import podcasts for yourself!"));
    }
    
    // Create background task for OPML import
    let _total_podcasts = import_request.podcasts.len();
    let task_id = state.task_manager.create_task(
        "opml_import".to_string(),
        import_request.user_id,
    ).await?;
    
    // Spawn the import task
    let _task_spawner = state.task_spawner.clone();
    let db_pool = state.db_pool.clone();
    let task_manager = state.task_manager.clone();
    let redis_client = state.redis_client.clone();
    let task_id_clone = task_id.clone();
    
    tokio::spawn(async move {
        process_opml_import(
            import_request,
            task_id_clone,
            db_pool,
            task_manager,
            redis_client,
        ).await;
    });
    
    Ok(Json(json!({
        "success": true,
        "message": "Import process started",
        "task_id": task_id
    })))
}

// Process OPML import in background - matches Python process_opml_import
async fn process_opml_import(
    import_request: OPMLImportRequest,
    task_id: String,
    db_pool: crate::database::DatabasePool,
    task_manager: std::sync::Arc<crate::services::task_manager::TaskManager>,
    redis_client: crate::redis_client::RedisClient,
) {
    let total_podcasts = import_request.podcasts.len();
    let progress_key = format!("import_progress:{}", import_request.user_id);
    
    // Initialize progress in Redis
    let _ = redis_client.set_ex(&progress_key, &json!({
        "current": 0,
        "total": total_podcasts,
        "current_podcast": ""
    }).to_string(), 3600).await; // 1 hour timeout
    
    // Update task status to running
    let _ = task_manager.update_task_progress(
        &task_id,
        0.0,
        Some("Starting OPML import".to_string()),
    ).await;
    
    for (index, podcast_url) in import_request.podcasts.iter().enumerate() {
        // Update progress in Redis
        let _ = redis_client.set_ex(&progress_key, &json!({
            "current": index + 1,
            "total": total_podcasts,
            "current_podcast": podcast_url
        }).to_string(), 3600).await;
        
        // Update progress
        let progress = ((index + 1) as f64 / total_podcasts as f64) * 100.0;
        let _ = task_manager.update_task_progress(
            &task_id,
            progress,
            Some(format!("Processing podcast {}/{}: {}", index + 1, total_podcasts, podcast_url)),
        ).await;
        
        // Try to get podcast values and add podcast with robust error handling
        match get_podcast_values_from_url(podcast_url, &db_pool).await {
            Ok((mut podcast_values, feed_body)) => {
                podcast_values.user_id = import_request.user_id;
                match db_pool.add_podcast_with_feed(&podcast_values, 0, None, None, Some(&feed_body), crate::services::sync::SyncOrigin::Pinepods).await {
                    Ok(_) => {
                        tracing::info!("✅ Successfully imported podcast: {}", podcast_url);
                    }
                    Err(e) => {
                        tracing::error!("❌ Database error importing podcast {}: {} - Continuing with next podcast", podcast_url, e);
                    }
                }
            }
            Err(e) => {
                tracing::error!("❌ Feed parsing error for {}: {} - Continuing with next podcast", podcast_url, e);
            }
        }
        
        // Small delay to allow other requests to be processed
        tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
    }
    
    // Mark task as completed (sets status to SUCCESS so the notification clears;
    // update_task_progress only ever sets the status to DOWNLOADING, which would
    // leave the notification stuck as an active task forever)
    let _ = task_manager.complete_task(
        &task_id,
        None,
        Some("OPML import completed".to_string()),
    ).await;

    // Clear progress from Redis
    let _ = redis_client.delete(&progress_key).await;
}

// Get podcast values from URL - simplified version of Python get_podcast_values
/// Also returns the fetched feed body, so the import reuses it for the episodes.
async fn get_podcast_values_from_url(url: &str, db_pool: &crate::database::DatabasePool) -> Result<(crate::handlers::podcasts::PodcastValues, String), AppError> {
    // Use the same feed-rs based parsing that manual add uses (which works correctly)
    // This avoids the ampersand truncation issue in the custom quick_xml parser
    
    // Use the working get_podcast_values function that manual add uses
    let (podcast_values_map, feed_body) = db_pool.get_podcast_values_with_body(url, 0, None, None).await
        .map_err(|e| AppError::internal(&format!("Failed to parse podcast feed: {}", e)))?;
    
    debug!("🎙️  Parsed podcast: title='{}', author='{}', description_len={}", 
        podcast_values_map.get("podcastname").unwrap_or(&"Unknown".to_string()),
        podcast_values_map.get("author").unwrap_or(&"Unknown".to_string()),
        podcast_values_map.get("description").unwrap_or(&"".to_string()).len());
    
    // Convert HashMap to PodcastValues struct
    let categories: std::collections::HashMap<String, String> = 
        serde_json::from_str(podcast_values_map.get("categories").unwrap_or(&"{}".to_string()))
        .unwrap_or_default();
    
    Ok((crate::handlers::podcasts::PodcastValues {
        pod_title: podcast_values_map.get("podcastname").unwrap_or(&"Unknown Podcast".to_string()).clone(),
        pod_artwork: podcast_values_map.get("artworkurl").unwrap_or(&"".to_string()).clone(),
        pod_author: podcast_values_map.get("author").unwrap_or(&"Unknown Author".to_string()).clone(),
        categories: categories,
        pod_description: podcast_values_map.get("description").unwrap_or(&"No description available".to_string()).clone(),
        pod_episode_count: podcast_values_map.get("episodecount").unwrap_or(&"0".to_string()).parse().unwrap_or(0),
        pod_feed_url: url.to_string(),
        pod_website: podcast_values_map.get("websiteurl").unwrap_or(&"".to_string()).clone(),
        pod_explicit: podcast_values_map.get("explicit").unwrap_or(&"False".to_string()) == "True",
        user_id: 0, // Will be set by the caller
    }, feed_body))
}

// OIDC Authentication Flow Endpoints

// Store OIDC state - enhanced to capture user's current URL
#[derive(Deserialize, utoipa::ToSchema)]
pub struct StoreStateRequest {
    pub state: String,
    pub client_id: String,
    pub origin_url: Option<String>, // URL user was on when they clicked OIDC login
    pub code_verifier: Option<String>, // PKCE code verifier for token exchange
    pub redirect_uri: Option<String>, // Exact redirect_uri sent in the authorize request
}

#[derive(Serialize, Deserialize)]
struct StoredOidcState {
    client_id: String,
    origin_url: Option<String>,
    code_verifier: Option<String>, // PKCE code verifier
    #[serde(default)]
    redirect_uri: Option<String>,
}

#[utoipa::path(
    post,
    path = "/store_state",
    tag = "auth",
    summary = "Store oidc state",
    request_body = StoreStateRequest,
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
    ),
)]
pub async fn store_oidc_state(
    State(state): State<crate::AppState>,
    Json(request): Json<StoreStateRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    // Store state in Redis with 10-minute expiration
    let state_key = format!("oidc_state:{}", request.state);
    
    let redirect_uri = match request.redirect_uri.as_deref() {
        Some(uri) => Some(crate::services::oidc::validate_redirect_uri(uri)
            .ok_or_else(|| AppError::bad_request("redirect_uri must be an http(s) URL ending in /api/auth/callback"))?),
        None => None,
    };

    if let Some(origin_url) = request.origin_url.as_deref() {
        if !origin_url_is_well_formed(origin_url) {
            return Err(AppError::bad_request("origin_url must be this server's web address or pinepods://auth/callback"));
        }
    }
    if state.db_pool.get_oidc_provider(&request.client_id).await?.is_none() {
        return Err(AppError::bad_request("Unknown OIDC provider"));
    }

    let stored_state = StoredOidcState {
        client_id: request.client_id,
        origin_url: request.origin_url,
        code_verifier: request.code_verifier,
        redirect_uri,
    };
    
    let state_json = serde_json::to_string(&stored_state)
        .map_err(|e| AppError::internal(&format!("Failed to serialize OIDC state: {}", e)))?;
    
    state.redis_client.set_ex(&state_key, &state_json, 600).await
        .map_err(|e| AppError::internal(&format!("Failed to store OIDC state: {}", e)))?;
    
    Ok(Json(serde_json::json!({ "status": "success" })))
}

const MOBILE_OIDC_CALLBACK: &str = "pinepods://auth/callback";

/// Hosts this server answers on: the callback request's own host, plus the configured public URLs.
fn oidc_allowed_hosts(headers: &HeaderMap) -> Vec<String> {
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
    let from_headers = [header("host"), header("x-forwarded-host").and_then(|h| h.split(',').next().map(|h| h.trim().to_string()))]
        .into_iter()
        .flatten()
        .map(|h| format!("http://{h}"));
    let from_env = ["SERVER_URL", crate::handlers::sync_settings::PUBLIC_URL_ENV]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok());
    from_headers
        .chain(from_env)
        .filter_map(|u| url::Url::parse(u.trim()).ok()?.host_str().map(str::to_ascii_lowercase))
        .collect()
}

/// Where the OIDC callback may send the browser: the mobile app's deep link, or the origin of a
/// web URL on one of `allowed_hosts`. `None` for anything else, so a login started with someone
/// else's origin can't hand them the key.
fn oidc_frontend_base(origin_url: &str, allowed_hosts: &[String]) -> Option<String> {
    if origin_url == MOBILE_OIDC_CALLBACK {
        return Some(MOBILE_OIDC_CALLBACK.to_string());
    }
    let url = url::Url::parse(origin_url).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    allowed_hosts.contains(&host).then(|| url.origin().ascii_serialization())
}

/// Checked when the state is stored; the host is checked again at the callback, against the
/// callback request's own host.
fn origin_url_is_well_formed(origin_url: &str) -> bool {
    origin_url == MOBILE_OIDC_CALLBACK
        || url::Url::parse(origin_url)
            .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
}

// Helper function to create proper redirect URLs for both web and mobile
fn create_oidc_redirect_url(frontend_base: &str, params: &str) -> String {
    let redirect_url = if frontend_base.starts_with("pinepods://") {
        // Mobile deep link - append params directly to the exact URL
        if frontend_base.contains('?') {
            // URL already has query params, append with &
            format!("{}&{}", frontend_base, params)
        } else {
            // URL has no query params, append with ?
            format!("{}?{}", frontend_base, params)
        }
    } else {
        // Web callback - use traditional path
        format!("{}/oauth/callback?{}", frontend_base, params)
    };
    redirect_url
}

// Exact membership for an OIDC role selector. Providers may return a single
// string (for example `sub`) or an array of role strings.
fn oidc_claim_has_role(claim: Option<&serde_json::Value>, role: &str) -> bool {
    match claim {
        Some(serde_json::Value::String(value)) => value == role,
        Some(serde_json::Value::Array(values)) => values.iter().any(|value| value.as_str() == Some(role)),
        _ => false,
    }
}

const MOBILE_REDIRECT_SCRIPT: &str = "setTimeout(function(){window.location.href=document.getElementById('target').dataset.href;},500);setTimeout(function(){document.querySelector('.loading').textContent='If the app didn\\'t open automatically, please open the PinePods app.';},3000);";

static MOBILE_REDIRECT_SCRIPT_HASH: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    use sha2::Digest;
    format!("sha256-{}", STANDARD.encode(sha2::Sha256::digest(MOBILE_REDIRECT_SCRIPT.as_bytes())))
});

fn escape_html_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

// Helper function to create appropriate response for mobile vs web
fn create_oidc_response(frontend_base: &str, params: &str) -> axum::response::Response {
    let redirect_url = create_oidc_redirect_url(frontend_base, params);
    
    if frontend_base.starts_with("pinepods://") {
        // Mobile deep link: a page whose fixed script follows the link held in an attribute, so the
        // link is never part of the script, and the CSP lets only that script run.
        let html_content = format!(r#"<!DOCTYPE html>
<html>
<head>
    <title>PinePods Authentication</title>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <style>
        body {{
            font-family: -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, sans-serif;
            margin: 0;
            padding: 40px 20px;
            background: #f5f5f5;
            text-align: center;
        }}
        .container {{
            max-width: 400px;
            margin: 0 auto;
            background: white;
            padding: 40px;
            border-radius: 12px;
            box-shadow: 0 2px 12px rgba(0,0,0,0.1);
        }}
        .logo {{
            color: #539e8a;
            font-size: 28px;
            font-weight: bold;
            margin-bottom: 20px;
        }}
        .message {{
            color: #333;
            margin-bottom: 20px;
            line-height: 1.5;
        }}
        .loading {{
            color: #666;
            font-size: 14px;
        }}
    </style>
</head>
<body>
    <div class="container" id="target" data-href="{}">
        <div class="logo">PinePods</div>
        <div class="message">Returning to the app</div>
        <div class="loading">Redirecting to app...</div>
    </div>
    <script>{}</script>
</body>
</html>"#, escape_html_attr(&redirect_url), MOBILE_REDIRECT_SCRIPT);

        let mut response = Html(html_content).into_response();
        response.headers_mut().insert(
            axum::http::header::CONTENT_SECURITY_POLICY,
            axum::http::HeaderValue::from_str(&format!(
                "default-src 'none'; style-src 'unsafe-inline'; script-src '{}'",
                *MOBILE_REDIRECT_SCRIPT_HASH
            ))
            .expect("ascii CSP"),
        );
        response
    } else {
        // Web callback - use normal redirect
        axum::response::Redirect::to(&redirect_url).into_response()
    }
}

// OIDC callback handler - matches Python /api/auth/callback endpoint
#[derive(Deserialize, utoipa::IntoParams)]
pub struct OIDCCallbackQuery {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
    pub error_description: Option<String>,
}

#[utoipa::path(
    get,
    path = "/callback",
    tag = "auth",
    summary = "Oidc callback",
    params(OIDCCallbackQuery),
    responses(
        (status = 302, description = "Redirect back to the application after OIDC login"),
    ),
)]
pub async fn oidc_callback(
    State(state): State<crate::AppState>,
    headers: HeaderMap,
    Query(query): Query<OIDCCallbackQuery>,
) -> Result<axum::response::Response, AppError> {
    // Construct base URL from request like Python version - EXACT match
    let base_url = construct_base_url_from_request(&headers)?;
    let default_frontend_base = base_url.replace("/api", "");
    
    // Handle OAuth errors first - EXACT match to Python
    if let Some(error) = query.error {
        let error_desc = query.error_description.unwrap_or_else(|| "Unknown error".to_string());
        tracing::error!("OIDC: Provider error: {} - {}", error, error_desc);
        return Ok(create_oidc_response(&default_frontend_base, &format!("error=provider_error&description={}", urlencoding::encode(&error_desc))));
    }

    // Validate required parameters - EXACT match to Python
    let auth_code = query.code.ok_or_else(|| AppError::bad_request("Missing authorization code"))?;
    let state_param = query.state.ok_or_else(|| AppError::bad_request("Missing state parameter"))?;

    // Get client_id, origin_url, and code_verifier from state
    let (client_id, stored_origin_url, code_verifier, stored_redirect_uri) = match state.redis_client.get_del(&format!("oidc_state:{}", state_param)).await {
        Ok(Some(state_json)) => {
            // Try to parse as new JSON format first
            if let Ok(stored_state) = serde_json::from_str::<StoredOidcState>(&state_json) {
                tracing::info!("OIDC: Retrieved state for client_id={}", stored_state.client_id);
                (stored_state.client_id, stored_state.origin_url, stored_state.code_verifier, stored_state.redirect_uri)
            } else {
                // Fallback to old format (just client_id string) for backwards compatibility
                (state_json, None, None, None)
            }
        },
        Ok(None) => {
            return Ok(create_oidc_response(&default_frontend_base, "error=invalid_state"));
        }
        Err(_) => {
            return Ok(create_oidc_response(&default_frontend_base, "error=internal_error"));
        }
    };

    // The browser is sent here with the new API key, so only to this server or the mobile app.
    let frontend_base = match stored_origin_url.as_deref() {
        Some(origin_url) => oidc_frontend_base(origin_url, &oidc_allowed_hosts(&headers)).unwrap_or_else(|| {
            tracing::warn!("OIDC: ignoring origin_url {:?}, which is not this server", origin_url);
            default_frontend_base.clone()
        }),
        None => default_frontend_base.clone(),
    };

    // The token request must repeat the authorize request's redirect_uri exactly (RFC 6749
    // 4.1.3). Rebuilding it from request headers loses non-default ports behind some proxies, so
    // use the client's own value and only derive one for clients that don't send it.
    let registered_redirect_uri = stored_redirect_uri
        .unwrap_or_else(|| format!("{}{}", base_url, crate::services::oidc::CALLBACK_PATH));

    // Get OIDC provider details - EXACT match to Python get_oidc_provider returning tuple
    let provider_tuple = match state.db_pool.get_oidc_provider(&client_id).await {
        Ok(Some(provider)) => provider,
        Ok(None) => {
            return Ok(create_oidc_response(&frontend_base, "error=invalid_provider"));
        }
        Err(_) => {
            return Ok(create_oidc_response(&frontend_base, "error=internal_error"));
        }
    };

    // Unpack provider details - EXACT match to Python unpacking
    let (provider_id, _client_id, client_secret, token_url, userinfo_url, name_claim, email_claim, username_claim, roles_claim, user_role, admin_role) = provider_tuple;

    // Exchange authorization code for access token - EXACT match to Python
    let client = reqwest::Client::new();
    let mut form_data = vec![
        ("grant_type", "authorization_code"),
        ("code", &auth_code),
        ("redirect_uri", &registered_redirect_uri),
        ("client_id", &client_id),
        ("client_secret", &client_secret),
    ];
    
    // Add PKCE code verifier if present
    if let Some(ref verifier) = code_verifier {
        form_data.push(("code_verifier", verifier));
        tracing::info!("OIDC: Using PKCE flow");
    }
    
    let token_response = match client.post(&token_url)
        .form(&form_data)
        .header("Accept", "application/json")
        .send()
        .await
    {
        Ok(response) => {
            let status = response.status();
            
            if status.is_success() {
                match response.json::<serde_json::Value>().await {
                    Ok(token_data) => {
                        tracing::info!("OIDC: Token exchange successful");
                        token_data
                    },
                    Err(e) => {
                        tracing::error!("OIDC: Failed to parse token response JSON: {}", e);
                        return Ok(create_oidc_response(&frontend_base, "error=token_exchange_failed"));
                    }
                }
            } else {
                let error_text = response.text().await.unwrap_or_else(|_| "Unknown error".to_string());
                tracing::error!("OIDC: Token exchange failed with status {}: {}", status, error_text);
                return Ok(create_oidc_response(&frontend_base, "error=token_exchange_failed"));
            }
        }
        Err(e) => {
            tracing::error!("OIDC: Token exchange request failed: {}", e);
            return Ok(create_oidc_response(&frontend_base, "error=token_exchange_failed"));
        }
    };

    let access_token = match token_response.get("access_token").and_then(|v| v.as_str()) {
        Some(token) => token,
        None => return Ok(create_oidc_response(&frontend_base, "error=token_exchange_failed")),
    };

    // Get user info from OIDC provider - EXACT match to Python
    let userinfo_response = match client.get(&userinfo_url)
        .header("Authorization", format!("Bearer {}", access_token))
        .header("User-Agent", "PinePods/1.0")
        .header("Accept", "application/json")
        .send()
        .await
    {
        Ok(response) if response.status().is_success() => {
            match response.json::<serde_json::Value>().await {
                Ok(user_info) => user_info,
                Err(_) => return Ok(create_oidc_response(&frontend_base, "error=userinfo_failed")),
            }
        }
        _ => return Ok(create_oidc_response(&frontend_base, "error=userinfo_failed")),
    };

    // Extract email with GitHub special handling - EXACT match to Python
    let email_field = email_claim
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("email");
    
    // Avoid logging the full userinfo payload (PII) at info level; gate the detail behind debug.
    tracing::debug!("OIDC Debug - email_claim: {:?}, email_field: {}, userinfo_response: {:?}", email_claim, email_field, userinfo_response);
    
    let mut email = userinfo_response.get(email_field).and_then(|v| v.as_str()).map(|s| s.to_string());
    
    // GitHub email handling - EXACT match to Python
    if email.is_none() && userinfo_url.contains("api.github.com") {
        if let Ok(emails_response) = client.get("https://api.github.com/user/emails")
            .header("Authorization", format!("Bearer {}", access_token))
            .header("User-Agent", "PinePods/1.0")
            .header("Accept", "application/json")
            .send()
            .await
        {
            if emails_response.status().is_success() {
                if let Ok(emails) = emails_response.json::<Vec<serde_json::Value>>().await {
                    // Find primary email
                    for email_obj in &emails {
                        if email_obj.get("primary").and_then(|v| v.as_bool()).unwrap_or(false) && 
                           email_obj.get("verified").and_then(|v| v.as_bool()).unwrap_or(false) {
                            email = email_obj.get("email").and_then(|v| v.as_str()).map(|s| s.to_string());
                            break;
                        }
                    }
                    // If no primary, take first verified
                    if email.is_none() {
                        for email_obj in &emails {
                            if email_obj.get("verified").and_then(|v| v.as_bool()).unwrap_or(false) {
                                email = email_obj.get("email").and_then(|v| v.as_str()).map(|s| s.to_string());
                                break;
                            }
                        }
                    }
                }
            }
        }
    }

    let email = match email {
        Some(e) => e,
        None => return Ok(create_oidc_response(&frontend_base, "error=email_required")),
    };

    // Role verification - EXACT match to Python
    if let (Some(roles_claim), Some(user_role)) = (roles_claim.as_ref().filter(|s| !s.is_empty()), user_role.as_ref().filter(|s| !s.is_empty())) {
        let claim = userinfo_response.get(roles_claim);
        if !matches!(claim, Some(serde_json::Value::String(_)) | Some(serde_json::Value::Array(_))) {
            return Ok(create_oidc_response(&frontend_base, "error=no_access&details=invalid_roles"));
        }
        let has_user_role = oidc_claim_has_role(claim, user_role);
        let has_admin_role = admin_role.as_ref().is_some_and(|role| oidc_claim_has_role(claim, role));
        if !has_user_role && !has_admin_role {
            return Ok(create_oidc_response(&frontend_base, "error=no_access"));
        }
    }

    // The provider's own ID for this person. GitHub's user API has `id` instead of `sub`.
    let subject = ["sub", "id"].iter().find_map(|claim| match userinfo_response.get(*claim) {
        Some(serde_json::Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(serde_json::Value::Number(n)) => Some(n.to_string()),
        _ => None,
    });

    // GitHub only shows and returns addresses it has verified.
    let email_verified = userinfo_url.contains("api.github.com")
        || match userinfo_response.get("email_verified") {
            Some(serde_json::Value::Bool(verified)) => *verified,
            Some(serde_json::Value::String(verified)) => verified.eq_ignore_ascii_case("true"),
            _ => false,
        };

    let linked_user = match subject.as_deref() {
        Some(sub) => state.db_pool.get_user_by_oidc_subject(provider_id, sub).await?,
        None => None,
    };

    let existing_user = match linked_user {
        Some(user) => Some(user),
        None => match state.db_pool.get_user_by_email(&email).await? {
            None => None,
            Some(user) => {
                let user_id = user.0;
                // An account already linked to an identity only signs in as that identity.
                if state.db_pool.has_oidc_link(user_id).await? {
                    tracing::warn!("OIDC: refused login for user {}: the account is linked to another identity", user_id);
                    return Ok(create_oidc_response(&frontend_base, "error=email_not_verified"));
                }
                // An email match only proves ownership when the provider checked the address.
                // Accounts OIDC created before subjects were recorded link on their next login.
                if !email_verified && !state.db_pool.is_oidc_account(user_id).await? {
                    tracing::warn!("OIDC: refused login for user {}: the provider doesn't report the email as verified", user_id);
                    return Ok(create_oidc_response(&frontend_base, "error=email_not_verified"));
                }
                if let Some(sub) = subject.as_deref() {
                    state.db_pool.link_oidc_subject(user_id, provider_id, sub).await?;
                }
                Some(user)
            }
        },
    };
    
    let name_field = name_claim
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("name");
    let fullname = userinfo_response.get(name_field)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    // Resolve the username claim, falling back instead of refusing the login.
    //
    // A provider saved without an explicit username claim is stored with the
    // literal "username" (see settings.rs), which standard OIDC providers do
    // not emit -- Authentik and others use preferred_username. The previous
    // strict lookup therefore rejected every first login against such an IdP
    // with user_creation_failed/username_claim_missing, even though the
    // account-creation path below already knows how to cope with no username
    // at all: it derives one from the email local part and de-duplicates it.
    //
    // The operator's own claim, resolved on its own. This is deliberately kept
    // separate from the fallback below: renaming an existing account must only
    // ever follow the claim the operator actually configured. A username here
    // is a credential, not a display name -- password login matches on it
    // (get_user_by_username) and every gpodder route is keyed by /:username --
    // so renaming someone because their IdP happens to send preferred_username
    // would silently break both for an account that was working.
    let configured_username = username_claim
        .as_deref()
        .filter(|s| !s.is_empty())
        .and_then(|claim| userinfo_response.get(claim).and_then(|v| v.as_str()))
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    // For choosing a name for a brand new account, the conventional spellings
    // are reasonable fallbacks. Empty strings are rejected at each step: the
    // creation path does not validate, so "" would otherwise be stored as-is
    // instead of falling through to the email-derived name.
    // Warn whenever the operator's claim was configured but did not resolve,
    // whether or not a fallback covered for it. A typo'd claim name, or one
    // holding a non-string or empty value, otherwise produces a login that
    // works while the configuration is quietly dead -- and renames, which
    // follow the configured claim alone, would silently never fire again.
    if username_claim.as_deref().is_some_and(|c| !c.is_empty()) && configured_username.is_none() {
        tracing::warn!(
            "OIDC: configured username claim '{}' is missing, empty, or not a string in the userinfo response; falling back",
            username_claim.as_deref().unwrap_or("")
        );
    }

    let username = configured_username.clone().or_else(|| {
        ["preferred_username", "username"]
            .iter()
            .find_map(|claim| {
                userinfo_response
                    .get(*claim)
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
            })
            .map(|s| s.to_string())
    });

    let user_id = if let Some((user_id, _email, current_username, _fullname, _is_admin)) = existing_user {
        // Existing user - EXACT match to Python
        let api_key = match state.db_pool.get_user_api_key(user_id).await? {
            Some(key) => key,
            None => state.db_pool.create_api_key(user_id).await?,
        };

        // Update user info - EXACT match to Python
        state.db_pool.set_fullname(user_id, &fullname).await?;

        // Update username if changed - only from the configured claim, never
        // from a fallback (see the resolution above).
        if let Some(new_username) = configured_username.as_ref() {
            if Some(new_username) != current_username.as_ref() {
                if !state.db_pool.check_usernames(new_username).await? {
                    state.db_pool.set_username(user_id, new_username).await?;
                }
            }
        }

        // Update admin role - EXACT match to Python
        if let (Some(roles_claim), Some(admin_role)) = (roles_claim.as_ref().filter(|s| !s.is_empty()), admin_role.as_ref().filter(|s| !s.is_empty())) {
            if let Some(roles) = userinfo_response.get(roles_claim) {
                let is_admin = oidc_claim_has_role(Some(roles), admin_role);
                state.db_pool.set_isadmin(user_id, is_admin).await?;
            }
        }

        tracing::info!("OIDC: Login successful for existing user");
        return Ok(create_oidc_response(&frontend_base, &format!("api_key={}&state={}", api_key, urlencoding::encode(&state_param))));
    } else {
        // Create new user - EXACT match to Python
        if username.is_none() {
            tracing::warn!(
                "OIDC: no username claim found in userinfo (configured claim: {}); deriving the username from the email address",
                username_claim.as_deref().unwrap_or("<unset>")
            );
        }
        let mut final_username = username.unwrap_or_else(|| email.split('@').next().unwrap_or(&email).to_lowercase());

        // An email of "" or "@example.com" derives an empty username, and
        // create_oidc_user does not validate. An empty username is not merely
        // untidy: it is what password login matches on and what every gpodder
        // route is keyed by. Refuse rather than create an unusable account.
        if final_username.trim().is_empty() {
            tracing::error!("OIDC: could not resolve a username from any claim or from the email address");
            return Ok(create_oidc_response(&frontend_base, "error=user_creation_failed&details=username_unresolvable"));
        }

        // Username conflict resolution - EXACT match to Python
        if state.db_pool.check_usernames(&final_username).await? {
            let base_username = final_username.clone();
            let mut counter = 1;
            const MAX_ATTEMPTS: i32 = 10;
            
            while counter <= MAX_ATTEMPTS {
                final_username = format!("{}_{}", base_username, counter);
                if !state.db_pool.check_usernames(&final_username).await? {
                    break;
                }
                counter += 1;
                if counter > MAX_ATTEMPTS {
                    return Ok(create_oidc_response(&frontend_base, "error=username_conflict"));
                }
            }
        }

        // Create user - EXACT match to Python
        match state.db_pool.create_oidc_user(&email, &fullname, &final_username).await {
            Ok(user_id) => {
                if let Some(sub) = subject.as_deref() {
                    state.db_pool.link_oidc_subject(user_id, provider_id, sub).await?;
                }
                let _api_key = state.db_pool.create_api_key(user_id).await?;
                
                // Set admin role for new user - EXACT match to Python
                if let (Some(roles_claim), Some(admin_role)) = (roles_claim.as_ref().filter(|s| !s.is_empty()), admin_role.as_ref().filter(|s| !s.is_empty())) {
                    if let Some(roles) = userinfo_response.get(roles_claim) {
                        let is_admin = oidc_claim_has_role(Some(roles), admin_role);
                        state.db_pool.set_isadmin(user_id, is_admin).await?;
                    }
                }
                
                user_id
            }
            Err(_) => return Ok(create_oidc_response(&frontend_base, "error=user_creation_failed")),
        }
    };

    let api_key = match state.db_pool.get_user_api_key(user_id).await? {
        Some(key) => key,
        None => state.db_pool.create_api_key(user_id).await?,
    };

    // Success - handle both web and mobile redirects
    tracing::info!("OIDC: Login successful for new user");
    Ok(create_oidc_response(&frontend_base, &format!("api_key={}&state={}", api_key, urlencoding::encode(&state_param))))
}

// Update user timezone
#[utoipa::path(
    put,
    path = "/update_timezone",
    tag = "auth",
    summary = "Update timezone",
    request_body = UpdateTimezoneRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn update_timezone(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(data): Json<UpdateTimezoneRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::forbidden("Your API key is either invalid or does not have correct permission"));
    }
    
    // Get user ID from API key for authorization check
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    
    // Allow the action if the API key belongs to the user
    if data.user_id != user_id_from_api_key {
        return Err(AppError::forbidden("You are not authorized to update timezone for other users"));
    }
    
    if data.timezone.parse::<chrono_tz::Tz>().is_err() {
        return Err(AppError::bad_request("Invalid timezone"));
    }

    let success = state.db_pool.update_user_timezone(data.user_id, &data.timezone).await?;
    
    if success {
        Ok(Json(json!({
            "success": true,
            "message": "Timezone updated successfully"
        })))
    } else {
        Err(AppError::not_found("User not found"))
    }
}

// Update user date format
#[utoipa::path(
    put,
    path = "/update_date_format",
    tag = "auth",
    summary = "Update date format",
    request_body = UpdateDateFormatRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn update_date_format(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(data): Json<UpdateDateFormatRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::forbidden("Your API key is either invalid or does not have correct permission"));
    }
    
    // Get user ID from API key for authorization check
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    
    // Allow the action if the API key belongs to the user
    if data.user_id != user_id_from_api_key {
        return Err(AppError::forbidden("You are not authorized to update date format for other users"));
    }
    
    let success = state.db_pool.update_user_date_format(data.user_id, &data.date_format).await?;
    
    if success {
        Ok(Json(json!({
            "success": true,
            "message": "Date format updated successfully"
        })))
    } else {
        Err(AppError::not_found("User not found"))
    }
}

// Update user time format
#[utoipa::path(
    put,
    path = "/update_time_format",
    tag = "auth",
    summary = "Update time format",
    request_body = UpdateTimeFormatRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn update_time_format(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(data): Json<UpdateTimeFormatRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::forbidden("Your API key is either invalid or does not have correct permission"));
    }
    
    // Get user ID from API key for authorization check
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    
    // Allow the action if the API key belongs to the user
    if data.user_id != user_id_from_api_key {
        return Err(AppError::forbidden("You are not authorized to update time format for other users"));
    }
    
    let success = state.db_pool.update_user_time_format(data.user_id, data.hour_pref).await?;
    
    if success {
        Ok(Json(json!({
            "success": true,
            "message": "Time format updated successfully"
        })))
    } else {
        Err(AppError::not_found("User not found"))
    }
}

// Get user auto complete seconds
#[utoipa::path(
    get,
    path = "/get_auto_complete_seconds/{user_id}",
    tag = "auth",
    summary = "Get auto complete seconds",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn get_auto_complete_seconds(
    headers: HeaderMap,
    Path(user_id): Path<i32>,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::forbidden("Your API key is either invalid or does not have correct permission"));
    }
    
    // Get user ID from API key for authorization check
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    
    // Allow the action if the API key belongs to the user
    if user_id != user_id_from_api_key {
        return Err(AppError::forbidden("You are not authorized to view auto complete seconds for other users"));
    }
    
    let auto_complete_seconds = state.db_pool.get_user_auto_complete_seconds(user_id).await?;
    
    Ok(Json(json!({
        "auto_complete_seconds": auto_complete_seconds
    })))
}

// Update user auto complete seconds
#[utoipa::path(
    put,
    path = "/update_auto_complete_seconds",
    tag = "auth",
    summary = "Update auto complete seconds",
    request_body = UpdateAutoCompleteSecondsRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
    ),
)]
pub async fn update_auto_complete_seconds(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(data): Json<UpdateAutoCompleteSecondsRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    
    // Verify API key
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::forbidden("Your API key is either invalid or does not have correct permission"));
    }
    
    // Get user ID from API key for authorization check
    let user_id_from_api_key = state.db_pool.get_user_id_from_api_key(&api_key).await?;
    
    // Allow the action if the API key belongs to the user
    if data.user_id != user_id_from_api_key {
        return Err(AppError::forbidden("You are not authorized to update auto complete seconds for other users"));
    }
    
    let success = state.db_pool.set_user_auto_complete_seconds(data.user_id, data.seconds).await?;
    
    if success {
        Ok(Json(json!({
            "success": true,
            "message": "Auto complete seconds updated successfully"
        })))
    } else {
        Err(AppError::not_found("User not found"))
    }
}

/// Where Add to queue puts an episode when the client doesn't choose.
#[utoipa::path(
    get,
    path = "/get_queue_add_position/{user_id}",
    tag = "auth",
    summary = "Get the default Add to queue position",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::QueueAddPositionSetting),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Another user's setting"),
    ),
)]
pub async fn get_queue_add_position(
    headers: HeaderMap,
    Path(user_id): Path<i32>,
    State(state): State<AppState>,
) -> Result<Json<crate::models::QueueAddPositionSetting>, AppError> {
    let api_key = extract_api_key(&headers)?;
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::forbidden("Your API key is either invalid or does not have correct permission"));
    }
    if user_id != state.db_pool.get_user_id_from_api_key(&api_key).await? {
        return Err(AppError::forbidden("You can only view your own queue setting"));
    }
    let position = state.db_pool.get_queue_add_position(user_id).await?;
    Ok(Json(crate::models::QueueAddPositionSetting { user_id, position }))
}

/// Set where Add to queue puts an episode when the client doesn't choose.
#[utoipa::path(
    put,
    path = "/update_queue_add_position",
    tag = "auth",
    summary = "Set the default Add to queue position",
    request_body = crate::models::QueueAddPositionSetting,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::QueueAddPositionSetting),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Another user's setting"),
    ),
)]
pub async fn update_queue_add_position(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(data): Json<crate::models::QueueAddPositionSetting>,
) -> Result<Json<crate::models::QueueAddPositionSetting>, AppError> {
    let api_key = extract_api_key(&headers)?;
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::forbidden("Your API key is either invalid or does not have correct permission"));
    }
    if data.user_id != state.db_pool.get_user_id_from_api_key(&api_key).await? {
        return Err(AppError::forbidden("You can only change your own queue setting"));
    }
    state.db_pool.set_queue_add_position(data.user_id, data.position).await?;
    Ok(Json(data))
}

/// Which episode count the Podcasts page shows for each podcast.
#[utoipa::path(
    get,
    path = "/get_podcast_count_display/{user_id}",
    tag = "auth",
    summary = "Get the Podcasts page episode count setting",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::PodcastCountDisplaySetting),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Another user's setting"),
    ),
)]
pub async fn get_podcast_count_display(
    headers: HeaderMap,
    Path(user_id): Path<i32>,
    State(state): State<AppState>,
) -> Result<Json<crate::models::PodcastCountDisplaySetting>, AppError> {
    let api_key = extract_api_key(&headers)?;
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::forbidden("Your API key is either invalid or does not have correct permission"));
    }
    if user_id != state.db_pool.get_user_id_from_api_key(&api_key).await? {
        return Err(AppError::forbidden("You can only view your own settings"));
    }
    let display = state.db_pool.get_podcast_count_display(user_id).await?;
    Ok(Json(crate::models::PodcastCountDisplaySetting { user_id, display }))
}

/// Set which episode count the Podcasts page shows: total or unplayed.
#[utoipa::path(
    put,
    path = "/update_podcast_count_display",
    tag = "auth",
    summary = "Set the Podcasts page episode count setting",
    request_body = crate::models::PodcastCountDisplaySetting,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::PodcastCountDisplaySetting),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Another user's setting"),
    ),
)]
pub async fn update_podcast_count_display(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(data): Json<crate::models::PodcastCountDisplaySetting>,
) -> Result<Json<crate::models::PodcastCountDisplaySetting>, AppError> {
    let api_key = extract_api_key(&headers)?;
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::forbidden("Your API key is either invalid or does not have correct permission"));
    }
    if data.user_id != state.db_pool.get_user_id_from_api_key(&api_key).await? {
        return Err(AppError::forbidden("You can only change your own settings"));
    }
    state.db_pool.set_podcast_count_display(data.user_id, data.display).await?;
    Ok(Json(data))
}

/// Whether a podcast the user subscribes to starts with auto-queue on (#648).
#[utoipa::path(
    get,
    path = "/get_auto_queue_new_podcasts/{user_id}",
    tag = "auth",
    summary = "Get the auto-queue default for new subscriptions",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::AutoQueueNewPodcastsSetting),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Another user's setting"),
    ),
)]
pub async fn get_auto_queue_new_podcasts(
    headers: HeaderMap,
    Path(user_id): Path<i32>,
    State(state): State<AppState>,
) -> Result<Json<crate::models::AutoQueueNewPodcastsSetting>, AppError> {
    let api_key = extract_api_key(&headers)?;
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::forbidden("Your API key is either invalid or does not have correct permission"));
    }
    if user_id != state.db_pool.get_user_id_from_api_key(&api_key).await? {
        return Err(AppError::forbidden("You can only view your own auto-queue setting"));
    }
    let enabled = state.db_pool.get_auto_queue_new_podcasts(user_id).await?;
    Ok(Json(crate::models::AutoQueueNewPodcastsSetting { user_id, enabled }))
}

/// Set whether a podcast the user subscribes to starts with auto-queue on. Podcasts the user
/// already has keep their own setting.
#[utoipa::path(
    put,
    path = "/update_auto_queue_new_podcasts",
    tag = "auth",
    summary = "Set the auto-queue default for new subscriptions",
    request_body = crate::models::AutoQueueNewPodcastsSetting,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::AutoQueueNewPodcastsSetting),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Another user's setting"),
    ),
)]
pub async fn update_auto_queue_new_podcasts(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(data): Json<crate::models::AutoQueueNewPodcastsSetting>,
) -> Result<Json<crate::models::AutoQueueNewPodcastsSetting>, AppError> {
    let api_key = extract_api_key(&headers)?;
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::forbidden("Your API key is either invalid or does not have correct permission"));
    }
    if data.user_id != state.db_pool.get_user_id_from_api_key(&api_key).await? {
        return Err(AppError::forbidden("You can only change your own auto-queue setting"));
    }
    state.db_pool.set_auto_queue_new_podcasts(data.user_id, data.enabled).await?;
    Ok(Json(data))
}

/// Whether the next episode in the queue starts when one ends (#754).
#[utoipa::path(
    get,
    path = "/get_auto_play_queue/{user_id}",
    tag = "auth",
    summary = "Get whether the queue plays automatically",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::AutoPlayQueueSetting),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Another user's setting"),
    ),
)]
pub async fn get_auto_play_queue(
    headers: HeaderMap,
    Path(user_id): Path<i32>,
    State(state): State<AppState>,
) -> Result<Json<crate::models::AutoPlayQueueSetting>, AppError> {
    let api_key = extract_api_key(&headers)?;
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::forbidden("Your API key is either invalid or does not have correct permission"));
    }
    if user_id != state.db_pool.get_user_id_from_api_key(&api_key).await? {
        return Err(AppError::forbidden("You can only view your own auto-play setting"));
    }
    let enabled = state.db_pool.get_auto_play_queue(user_id).await?;
    Ok(Json(crate::models::AutoPlayQueueSetting { user_id, enabled }))
}

/// Set whether the next episode in the queue starts when one ends. Playlists and a podcast's
/// own auto-play next aren't affected.
#[utoipa::path(
    put,
    path = "/update_auto_play_queue",
    tag = "auth",
    summary = "Set whether the queue plays automatically",
    request_body = crate::models::AutoPlayQueueSetting,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::AutoPlayQueueSetting),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Another user's setting"),
    ),
)]
pub async fn update_auto_play_queue(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(data): Json<crate::models::AutoPlayQueueSetting>,
) -> Result<Json<crate::models::AutoPlayQueueSetting>, AppError> {
    let api_key = extract_api_key(&headers)?;
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::forbidden("Your API key is either invalid or does not have correct permission"));
    }
    if data.user_id != state.db_pool.get_user_id_from_api_key(&api_key).await? {
        return Err(AppError::forbidden("You can only change your own auto-play setting"));
    }
    state.db_pool.set_auto_play_queue(data.user_id, data.enabled).await?;
    Ok(Json(data))
}

/// The options a podcast starts with when the user subscribes to it.
#[utoipa::path(
    get,
    path = "/new_podcast_defaults/{user_id}",
    tag = "auth",
    summary = "Get the default options for new subscriptions",
    params(("user_id" = i32, Path)),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = crate::models::NewPodcastDefaults),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Another user's settings"),
    ),
)]
pub async fn get_new_podcast_defaults(
    headers: HeaderMap,
    Path(user_id): Path<i32>,
    State(state): State<AppState>,
) -> Result<Json<crate::models::NewPodcastDefaults>, AppError> {
    let api_key = extract_api_key(&headers)?;
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::forbidden("Your API key is either invalid or does not have correct permission"));
    }
    if user_id != state.db_pool.get_user_id_from_api_key(&api_key).await? {
        return Err(AppError::forbidden("You can only view your own podcast defaults"));
    }
    Ok(Json(state.db_pool.get_new_podcast_defaults(user_id).await?))
}

/// A demo refuses the options its own settings pages can't turn on either.
fn refuse_blocked_option(state: &AppState, option: crate::models::PodcastOption) -> Result<(), AppError> {
    use crate::models::PodcastOption;
    match option {
        PodcastOption::AutoDownload | PodcastOption::TrimSilence => crate::services::demo::ensure_allowed(state),
        _ => Ok(()),
    }
}

/// Set one option podcasts start with when the user subscribes. Podcasts the user already has
/// keep their own setting; `apply_option_to_podcasts` changes those.
#[utoipa::path(
    put,
    path = "/new_podcast_defaults",
    tag = "auth",
    summary = "Set a default option for new subscriptions",
    request_body = crate::models::SetPodcastOptionRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Every default, after the change", body = crate::models::NewPodcastDefaults),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Another user's settings"),
    ),
)]
pub async fn set_new_podcast_default(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(data): Json<crate::models::SetPodcastOptionRequest>,
) -> Result<Json<crate::models::NewPodcastDefaults>, AppError> {
    let api_key = extract_api_key(&headers)?;
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::forbidden("Your API key is either invalid or does not have correct permission"));
    }
    if data.user_id != state.db_pool.get_user_id_from_api_key(&api_key).await? {
        return Err(AppError::forbidden("You can only change your own podcast defaults"));
    }
    refuse_blocked_option(&state, data.option)?;
    state.db_pool.set_new_podcast_default(data.user_id, data.option, data.enabled).await?;
    Ok(Json(state.db_pool.get_new_podcast_defaults(data.user_id).await?))
}

/// Turn one option on or off for every podcast the user already subscribes to (not YouTube
/// channels or local podcasts). It takes effect for episodes that arrive from then on: nothing
/// already published is downloaded or queued.
#[utoipa::path(
    post,
    path = "/apply_option_to_podcasts",
    tag = "auth",
    summary = "Set an option on all existing subscriptions",
    request_body = crate::models::SetPodcastOptionRequest,
    security(("api_key" = [])),
    responses(
        (status = 200, description = "`updated`: how many podcasts changed", body = serde_json::Value),
        (status = 401, description = "Invalid or missing API key"),
        (status = 403, description = "Another user's podcasts"),
    ),
)]
pub async fn apply_option_to_podcasts(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(data): Json<crate::models::SetPodcastOptionRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let api_key = extract_api_key(&headers)?;
    if !state.db_pool.verify_api_key(&api_key).await? {
        return Err(AppError::forbidden("Your API key is either invalid or does not have correct permission"));
    }
    if data.user_id != state.db_pool.get_user_id_from_api_key(&api_key).await? {
        return Err(AppError::forbidden("You can only change your own podcasts"));
    }
    refuse_blocked_option(&state, data.option)?;
    let updated = state.db_pool.set_option_for_all_podcasts(data.user_id, data.option, data.enabled).await?;
    Ok(Json(serde_json::json!({ "updated": updated })))
}

// Password reset endpoint - Always returns success for security (prevents username enumeration)
#[utoipa::path(
    post,
    path = "/reset_password_create_code",
    tag = "auth",
    summary = "Reset password create code",
    request_body = ResetCodeRequest,
    responses(
        (status = 200, description = "Success", body = ResetCodeResponse),
    ),
)]
pub async fn reset_password_create_code(
    State(state): State<AppState>,
    Json(request): Json<ResetCodeRequest>,
) -> Result<Json<ResetCodeResponse>, AppError> {
    // Check if standard login is disabled in favor of OIDC-only authentication
    if state.config.oidc.disable_standard_login {
        return Err(AppError::forbidden("Password reset is disabled when using OIDC-only authentication. Please use your OIDC provider for password management."));
    }
    // Throttle reset-code emails per address to prevent spamming a user's inbox.
    enforce_rate_limit(&state, &format!("reset_create:{}", request.email.to_lowercase()), 3, 600).await?;
    // Get email settings to check if they're configured
    let email_settings = state.db_pool.get_email_settings().await?;
    if let Some(settings) = email_settings {
        if settings.server_name == "default_server" {
            // Even if email isn't configured, return success to prevent enumeration
            return Ok(Json(ResetCodeResponse { code_created: true }));
        }
        
        // Check if user exists with given username and email
        let user_exists = state.db_pool.check_reset_user(&request.username.to_lowercase(), &request.email).await.unwrap_or(false);
        
        if user_exists {
            // Create password reset code only if user exists
            if let Ok(Some(code)) = state.db_pool.reset_password_create_code(&request.email).await {
                // Create email payload
                let email_request = crate::handlers::settings::SendEmailRequest {
                    to_email: request.email.clone(),
                    subject: "Pinepods Password Reset Code".to_string(),
                    message: format!("Your password reset code is {}", code),
                };
                
                // Try to send the email - if it fails, silently remove the reset code
                if crate::handlers::settings::send_email_with_settings(&settings, &email_request).await.is_err() {
                    let _ = state.db_pool.reset_password_remove_code(&request.email).await;
                }
            }
        }
        
        // Always return success regardless of user existence or email sending result
        Ok(Json(ResetCodeResponse { code_created: true }))
    } else {
        // Always return success even if email settings aren't configured
        Ok(Json(ResetCodeResponse { code_created: true }))
    }
}

// Verify reset code and reset password endpoint - matches Python api_verify_and_reset_password_route exactly  
#[utoipa::path(
    post,
    path = "/verify_and_reset_password",
    tag = "auth",
    summary = "Verify and reset password",
    request_body = VerifyAndResetPasswordRequest,
    responses(
        (status = 200, description = "Success", body = VerifyAndResetPasswordResponse),
    ),
)]
pub async fn verify_and_reset_password(
    State(state): State<AppState>,
    Json(request): Json<VerifyAndResetPasswordRequest>,
) -> Result<Json<VerifyAndResetPasswordResponse>, AppError> {
    // Check if standard login is disabled in favor of OIDC-only authentication
    if state.config.oidc.disable_standard_login {
        return Err(AppError::forbidden("Password reset is disabled when using OIDC-only authentication. Please use your OIDC provider for password management."));
    }
    // Throttle reset-code verification per address to prevent brute-forcing the code.
    enforce_rate_limit(&state, &format!("reset_verify:{}", request.email.to_lowercase()), 5, 300).await?;
    // Verify the reset code
    let code_valid = state.db_pool.verify_reset_code(&request.email, &request.reset_code).await?;
    
    match code_valid {
        None => {
            // User not found
            return Err(AppError::not_found("User not found"));
        }
        Some(false) => {
            // Code is invalid or expired
            return Err(AppError::bad_request("Code is invalid"));
        }
        Some(true) => {
            // Code is valid, proceed with password reset
        }
    }
    
    // Reset the password (the new_password should already be hashed by the frontend)
    let message = state.db_pool.reset_password_prompt(&request.email, &request.new_password).await?;
    
    match message {
        Some(msg) => Ok(Json(VerifyAndResetPasswordResponse { message: msg })),
        None => Err(AppError::internal("Failed to reset password")),
    }
}

// Construct base URL from request headers (matches Python request.base_url)
fn construct_base_url_from_request(headers: &HeaderMap) -> Result<String, AppError> {
    // Get Host header (required)
    let host = headers
        .get("host")
        .ok_or_else(|| AppError::bad_request("Missing Host header"))?
        .to_str()
        .map_err(|_| AppError::bad_request("Invalid Host header"))?;

    // Check for X-Forwarded-Proto header to determine scheme
    let scheme = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("http");

    let mut base_url = format!("{}://{}", scheme, host);
    
    tracing::debug!("OIDC Debug - Headers: Host={}, X-Forwarded-Proto={:?}, X-Forwarded-Host={:?}, X-Forwarded-Port={:?}, constructed base_url={}", 
        host, 
        headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok()),
        headers.get("x-forwarded-host").and_then(|v| v.to_str().ok()),
        headers.get("x-forwarded-port").and_then(|v| v.to_str().ok()),
        base_url
    );

    // Force HTTPS if running in production (not localhost)
    if !base_url.starts_with("http://localhost") && base_url.starts_with("http:") {
        base_url = format!("https:{}", &base_url[5..]);
    }

    Ok(base_url)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oidc_scalar_role_claims_require_exact_matching() {
        let subject = serde_json::json!("owner-subject");
        assert!(oidc_claim_has_role(Some(&subject), "owner-subject"));
        for role in ["owner", "Owner-subject", "owner-subject ", "other-subject"] {
            assert!(!oidc_claim_has_role(Some(&subject), role));
        }
    }

    #[test]
    fn oidc_array_role_claims_keep_exact_membership() {
        let roles = serde_json::json!(["listener", "admin", 123, null]);
        assert!(oidc_claim_has_role(Some(&roles), "listener"));
        assert!(oidc_claim_has_role(Some(&roles), "admin"));
        assert!(!oidc_claim_has_role(Some(&roles), "123"));
        assert!(!oidc_claim_has_role(Some(&roles), "missing"));
    }

    #[test]
    fn oidc_missing_or_malformed_role_claims_deny_access() {
        assert!(!oidc_claim_has_role(None, "admin"));
        for claim in [serde_json::json!(null), serde_json::json!(true), serde_json::json!(123), serde_json::json!({"admin": true}), serde_json::json!([])] {
            assert!(!oidc_claim_has_role(Some(&claim), "admin"));
        }
    }

    fn hosts(h: &[&str]) -> Vec<String> {
        h.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn oidc_redirects_only_to_this_server_or_the_mobile_app() {
        let allowed = hosts(&["pods.example.com"]);
        assert_eq!(oidc_frontend_base("https://pods.example.com", &allowed).as_deref(), Some("https://pods.example.com"));
        assert_eq!(oidc_frontend_base("https://Pods.Example.com:8443/login?x=1", &allowed).as_deref(), Some("https://pods.example.com:8443"));
        assert_eq!(oidc_frontend_base("pinepods://auth/callback", &allowed).as_deref(), Some("pinepods://auth/callback"));

        for hostile in [
            "pinepods://auth/callback?server=x",
            "pinepods://auth/callback?x=';alert(1)//",
            "https://attacker.example",
            "https://pods.example.com.attacker.example",
            "https://pods.example.com@attacker.example",
            "//attacker.example",
            "attacker.example",
            "javascript:alert(1)",
            "pinepods://auth/callbackevil",
            "",
        ] {
            assert_eq!(oidc_frontend_base(hostile, &allowed), None, "{hostile}");
        }
    }

    #[test]
    fn oidc_allowed_hosts_come_from_the_request() {
        let mut headers = HeaderMap::new();
        headers.insert("host", "pinepods:8040".parse().unwrap());
        headers.insert("x-forwarded-host", "Pods.Example.com, proxy.internal".parse().unwrap());
        let allowed = oidc_allowed_hosts(&headers);
        assert!(allowed.contains(&"pinepods".to_string()));
        assert!(allowed.contains(&"pods.example.com".to_string()));
        assert!(!allowed.contains(&"proxy.internal".to_string()));
    }
}
