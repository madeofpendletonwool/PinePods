//! Public demo mode (`DEMO_MODE=true`).
//!
//! Visitors press "Try the demo" on the login page and get a throwaway account
//! ([`start_session`]) that is deleted `DEMO_SESSION_MINUTES` later ([`reap_expired`]). Everything
//! that would write files to the server, send mail, reach servers the visitor names, run heavy
//! background work or manage accounts and the server is refused, in two layers:
//!
//! * [`guard`], a middleware in front of every route, refuses those requests (see [`is_blocked`]);
//! * the task spawner refuses downloads, transcription and ad detection however they are
//!   started, so work that never passes through a route (auto-download during a feed refresh,
//!   YouTube audio) can't write files either.

use std::collections::{HashMap, VecDeque};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use axum::{
    extract::{Request, State},
    http::{HeaderMap, Method},
    middleware::Next,
    response::{IntoResponse, Response},
};
use rand::RngExt;
use serde::Serialize;
use tracing::{info, warn};

use crate::{
    error::{AppError, AppResult},
    AppState,
};

/// What a refused request says.
pub const DISABLED_MESSAGE: &str = "This is turned off on the PinePods demo. Install PinePods to use it.";

/// Refuse the request when the server is a demo.
pub fn ensure_allowed(state: &AppState) -> AppResult<()> {
    if state.config.demo.enabled {
        Err(AppError::forbidden(DISABLED_MESSAGE))
    } else {
        Ok(())
    }
}

/// `/api/data/...` operations refused on a demo, whatever the method.
const BLOCKED_ANY_METHOD: &[&str] = &[
    // Read the server's folders, start yt-dlp, or reach a server the visitor names.
    "list_local_directories",
    "detect_local_cover",
    "search_youtube_channels",
    "check_youtube_channel",
    "find_linked_episode",
    "add_single_episode",
    "refresh_gpodder_subscriptions",
    "generate_mfa_secret",
    // Devices on the server's own network.
    "cast",
    "plugins",
    // Fetches a whole episode and runs ffmpeg.
    "notes/audio",
    "notes/share",
    "notes/video",
    // Runs a language model.
    "ask",
];

/// `/api/data/...` operations refused on a demo when they change something (any method but GET).
const BLOCKED_WRITES: &[&str] = &[
    // Server downloads and their settings
    "download_podcast",
    "download_all_podcast",
    "bulk_download_episodes",
    "enable_auto_download",
    "enable_disable_downloads",
    "download_metadata_settings",
    // Files on the server
    "add_local_podcast",
    "add_local_podcast_artwork",
    "refresh_local_podcast",
    "backup_server",
    "restore_server",
    "schedule_backup",
    "list_backup_files",
    "restore_backup_file",
    "manual_backup_to_directory",
    "delete_backup_file",
    // Bulk work
    "import_opml",
    // Accounts and sign-in
    "create_first",
    "add_user",
    "add_login_user",
    "set_password",
    "user/delete",
    "user/set_email",
    "user/set_username",
    "user/set_isadmin",
    "reset_password_create_code",
    "verify_and_reset_password",
    "create_api_key",
    "delete_api_key",
    "verify_temp_mfa",
    "save_mfa_secret",
    "delete_mfa",
    "enable_disable_self_service",
    // Mail and notifications to outside services
    "save_email_settings",
    "send_test_email",
    "send_email",
    "user/notification_settings",
    "user/test_notification",
    // Single sign-on
    "add_oidc_provider",
    "oidc_discovery",
    "update_oidc_provider",
    "remove_oidc_provider",
    // Sync to outside servers
    "add_gpodder_server",
    "verify_gpodder_auth",
    "remove_podcast_sync",
    "gpodder/toggle",
    // AI (heavy, and the models are the server's)
    "transcribe_episode",
    "uploaded_transcript",
    "bulk_transcribe_episodes",
    "adjust_auto_transcribe",
    "detect_ads",
    "adjust_auto_ad_detect",
    "detect_silence",
    "adjust_silence_trim",
    "ai_enabled",
    "ai_settings",
    "ai_pull_model",
    "semantic_search",
    "podcast_semantic_search",
    // YouTube (yt-dlp, and its audio is downloaded to the server)
    "youtube/subscribe",
    "ytdlp_settings",
    "ytdlp_update",
    // Server-wide services
    "update_services",
    // Which private addresses the server may fetch from (the check resolves any host)
    "trusted_networks",
];

/// Whether a demo refuses `method path`.
pub fn is_blocked(method: &Method, path: &str) -> bool {
    let path = path.trim_end_matches('/');
    let write = method != Method::GET && method != Method::HEAD && method != Method::OPTIONS;
    let under = |prefix: &str| path == prefix || path.starts_with(&format!("{prefix}/"));

    // The gpodder protocol, for outside apps: a demo account has no password they could use.
    if under("/api/2") || under("/subscriptions") {
        return true;
    }
    // Plugins, whose tokens would outlive the visit.
    if under("/api/plugin") || under("/ws/api/plugin") {
        return true;
    }
    // Sync with outside servers, and app passwords.
    if under("/api/sync") || under("/api/gpodder") {
        return write || path == "/api/gpodder/test-connection";
    }
    let Some(op) = path.strip_prefix("/api/data/") else { return false };
    let matches = |name: &&str| op == *name || op.starts_with(&format!("{name}/"));
    BLOCKED_ANY_METHOD.iter().any(matches) || (write && BLOCKED_WRITES.iter().any(matches))
}

/// Middleware: refuse what a demo doesn't allow (see [`is_blocked`]).
pub async fn guard(State(state): State<AppState>, req: Request, next: Next) -> Response {
    if state.config.demo.enabled && is_blocked(req.method(), req.uri().path()) {
        return AppError::forbidden(DISABLED_MESSAGE).into_response();
    }
    next.run(req).await
}

/// A new demo account, as the login page receives it.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct DemoSession {
    pub user_id: i32,
    pub username: String,
    pub api_key: String,
    /// When the account is deleted, in seconds since 1970.
    pub expires_at: i64,
}

/// Recent new sessions per client address, for [`take_rate_slot`].
static RECENT: LazyLock<Mutex<HashMap<String, VecDeque<Instant>>>> = LazyLock::new(Default::default);
const RATE_WINDOW: Duration = Duration::from_secs(3600);

/// The visitor's address. The container's nginx appends to X-Forwarded-For, so the first entry
/// is the client as the outermost proxy saw it. A client can forge it; the cap on accounts
/// ([`crate::config::DemoConfig::max_sessions`]) is the real limit.
pub fn client_address(headers: &HeaderMap) -> Option<String> {
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
    header("x-forwarded-for")
        .and_then(|v| v.split(',').next().map(|s| s.trim().to_string()))
        .or_else(|| header("x-real-ip"))
        .filter(|s| !s.is_empty())
}

/// Count a new session for `client`, unless it already had `limit` in the last hour.
fn take_rate_slot(client: &str, limit: usize, now: Instant) -> bool {
    let mut recent = RECENT.lock().unwrap_or_else(|e| e.into_inner());
    recent.retain(|_, times| {
        while times.front().is_some_and(|t| now.duration_since(*t) >= RATE_WINDOW) {
            times.pop_front();
        }
        !times.is_empty()
    });
    let times = recent.entry(client.to_string()).or_default();
    if times.len() >= limit {
        return false;
    }
    times.push_back(now);
    true
}

fn random_string(len: usize, charset: &[u8]) -> String {
    let mut rng = rand::rng();
    (0..len).map(|_| charset[rng.random_range(0..charset.len())] as char).collect()
}

/// Create a demo account for a visitor and subscribe it to the starter feeds.
pub async fn start_session(state: &AppState, client: Option<&str>) -> AppResult<DemoSession> {
    let demo = &state.config.demo;
    if !demo.enabled {
        return Err(AppError::not_found("This server isn't a demo"));
    }

    // Make room first, so an expired account doesn't count against the cap.
    if let Err(e) = reap_expired(state).await {
        warn!("Removing expired demo accounts failed: {}", e);
    }
    if state.db_pool.count_demo_users().await? >= demo.max_sessions {
        return Err(AppError::service_unavailable(
            "The demo is full right now. Please try again in a few minutes.",
        ));
    }
    if let Some(client) = client {
        if !take_rate_slot(client, demo.sessions_per_ip_hour, Instant::now()) {
            return Err(AppError::too_many_requests(
                "You've started several demos recently. Please try again later.",
            ));
        }
    }

    let started = chrono::Utc::now().timestamp();

    // Nobody signs in with the password; it only has to be a real hash nobody knows.
    let password = random_string(32, b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789");
    let hashed_pw = tokio::task::spawn_blocking(move || {
        use argon2::PasswordHasher;
        argon2::Argon2::default().hash_password(password.as_bytes()).map(|h| h.to_string())
    })
    .await
    .map_err(|e| AppError::internal(format!("Hashing failed: {e}")))?
    .map_err(|e| AppError::internal(format!("Hashing failed: {e}")))?;

    let mut created = None;
    for _ in 0..3 {
        let username = format!("demo-{}", random_string(6, b"abcdefghjkmnpqrstuvwxyz23456789"));
        match state.db_pool.create_demo_user(&username, &hashed_pw).await {
            Ok((user_id, api_key)) => {
                created = Some((user_id, username, api_key));
                break;
            }
            // Most likely a username already taken; try another.
            Err(e) => warn!("Creating demo account {} failed: {}", username, e),
        }
    }
    let (user_id, username, api_key) =
        created.ok_or_else(|| AppError::internal("Could not create a demo account"))?;
    info!("Started demo session for {} (user {})", username, user_id);

    seed(state, user_id).await;

    Ok(DemoSession {
        user_id,
        username,
        api_key,
        expires_at: started + demo.session_minutes * 60,
    })
}

/// How long the login waits for the starter feeds before letting the visitor in; the rest
/// keep loading in the background.
const SEED_WAIT: Duration = Duration::from_secs(5);

/// Subscribe a new demo account to the starter feeds, all at once.
async fn seed(state: &AppState, user_id: i32) {
    let feeds = state.config.demo.seed_feeds.clone();
    if feeds.is_empty() {
        return;
    }
    let tasks: Vec<_> = feeds
        .into_iter()
        .map(|feed_url| {
            let db = state.db_pool.clone();
            tokio::spawn(async move {
                let result = async {
                    let (values, body) = db.get_podcast_values_with_body(&feed_url, user_id, None, None).await?;
                    db.add_podcast_from_values(
                        &values,
                        user_id,
                        30,
                        None,
                        None,
                        Some(&body),
                        crate::services::sync::SyncOrigin::Pinepods,
                    )
                    .await
                }
                .await;
                if let Err(e) = result {
                    warn!("Subscribing demo user {} to {} failed: {}", user_id, feed_url, e);
                }
            })
        })
        .collect();
    if tokio::time::timeout(SEED_WAIT, futures::future::join_all(tasks)).await.is_err() {
        info!("Starter feeds for demo user {} are still loading", user_id);
    }
}

/// When this account's demo session ends, in seconds since 1970; `None` for a normal account.
pub async fn session_expires_at(state: &AppState, user_id: i32) -> AppResult<Option<i64>> {
    let started = state.db_pool.demo_session_started(user_id).await?;
    Ok(started.map(|s| s + state.config.demo.session_minutes * 60))
}

/// Delete the demo accounts whose session is over. Returns how many were deleted.
pub async fn reap_expired(state: &AppState) -> AppResult<usize> {
    if !state.config.demo.enabled {
        return Ok(0);
    }
    let expired = state.db_pool.expired_demo_users(state.config.demo.session_minutes).await?;
    let mut deleted = 0;
    for user_id in expired {
        match state.db_pool.delete_user(user_id).await {
            Ok(()) => deleted += 1,
            Err(e) => warn!("Deleting expired demo user {} failed: {}", user_id, e),
        }
    }
    if deleted > 0 {
        info!("Deleted {} expired demo account(s)", deleted);
    }
    Ok(deleted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downloads_files_and_admin_writes_are_blocked() {
        for path in [
            "/api/data/download_podcast",
            "/api/data/download_all_podcast",
            "/api/data/bulk_download_episodes",
            "/api/data/add_local_podcast",
            "/api/data/import_opml",
            "/api/data/set_password/3",
            "/api/data/user/delete/3",
            "/api/data/youtube/subscribe",
            "/api/data/create_first",
            "/api/data/update_services/podping",
            "/api/sync/server/app-passwords",
            "/api/data/trusted_networks",
            "/api/data/trusted_networks/check",
            "/api/data/find_linked_episode",
            "/api/data/add_single_episode",
            "/api/data/plugins",
            "/api/data/plugins/3/actions/send",
            "/api/plugin/v1/me",
            "/api/plugin/v1/interface",
        ] {
            assert!(is_blocked(&Method::POST, path), "{path} should be blocked");
        }
    }

    #[test]
    fn reading_and_listening_stay_allowed() {
        for (method, path) in [
            (Method::GET, "/api/data/download_status"),
            (Method::GET, "/api/data/user/notification_settings"),
            (Method::GET, "/api/data/ai_settings"),
            (Method::GET, "/api/sync/server"),
            (Method::POST, "/api/data/add_podcast"),
            (Method::POST, "/api/data/add_custom_podcast"),
            (Method::POST, "/api/data/backup_user"),
            (Method::PUT, "/api/data/update_user_language"),
            (Method::GET, "/api/episodes/5/download"),
            // A name that only starts like a blocked one.
            (Method::POST, "/api/data/download_podcast_extra"),
        ] {
            assert!(!is_blocked(&method, path), "{method} {path} should be allowed");
        }
    }

    #[test]
    fn side_effect_reads_and_the_gpodder_protocol_are_blocked() {
        assert!(is_blocked(&Method::GET, "/api/data/list_local_directories"));
        assert!(is_blocked(&Method::GET, "/api/data/search_youtube_channels"));
        assert!(is_blocked(&Method::GET, "/api/data/generate_mfa_secret/4"));
        assert!(is_blocked(&Method::GET, "/api/gpodder/test-connection"));
        assert!(is_blocked(&Method::GET, "/api/data/plugins/admin"));
        assert!(is_blocked(&Method::GET, "/api/data/plugins/interfaces"));
        assert!(is_blocked(&Method::PUT, "/api/data/plugins/3/settings"));
        assert!(is_blocked(&Method::GET, "/api/plugin/v1/me"));
        assert!(is_blocked(&Method::GET, "/ws/api/plugin/connect"));
        assert!(is_blocked(&Method::GET, "/api/2/subscriptions/demo"));
        assert!(is_blocked(&Method::POST, "/api/2/auth/demo/login.json"));
        assert!(is_blocked(&Method::GET, "/subscriptions/demo"));
    }

    #[test]
    fn each_client_gets_a_few_sessions_an_hour() {
        let now = Instant::now();
        let client = "rate-test-client";
        assert!(take_rate_slot(client, 2, now));
        assert!(take_rate_slot(client, 2, now));
        assert!(!take_rate_slot(client, 2, now));
        assert!(take_rate_slot("rate-test-other", 2, now));
        assert!(take_rate_slot(client, 2, now + RATE_WINDOW));
    }

    #[test]
    fn client_address_prefers_the_first_forwarded_entry() {
        let mut headers = HeaderMap::new();
        headers.insert("x-real-ip", "10.0.0.9".parse().unwrap());
        assert_eq!(client_address(&headers).as_deref(), Some("10.0.0.9"));
        headers.insert("x-forwarded-for", "203.0.113.4, 10.0.0.9".parse().unwrap());
        assert_eq!(client_address(&headers).as_deref(), Some("203.0.113.4"));
    }
}
