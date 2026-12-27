//! Plugins: outside programs that use `/api/plugin/v1` for one user, with a token of their own.
//!
//! A token is not an API key. It works only for plugin routes, and only for the scopes its user
//! gave it; an API key doesn't work there. Every request looks the token up again, so a revoked
//! one stops at once. What outlives a request, such as a socket, waits on [`until_revoked`].

pub mod controls;
pub mod db;
pub mod describe;
pub mod subject;
pub mod ui;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::http::{header::AUTHORIZATION, HeaderMap};
use chrono::Utc;
use futures::StreamExt;
use rand::{rngs::SysRng, TryRng};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::{broadcast, Mutex, OwnedRwLockReadGuard, RwLock};
use tokio_util::sync::CancellationToken;

use crate::{
    error::{AppError, AppResult},
    services::demo,
    AppState,
};
pub use db::Plugin;

const TOKEN_PREFIX: &str = "ppl_";
const TOKEN_BYTES: usize = 32;
pub const MAX_PER_USER: i64 = 20;
pub const MAX_NAME_CHARS: usize = 64;

/// How exact "last seen" is, and so how often it's written.
const SEEN_EVERY: Duration = Duration::from_secs(60);
/// A live connection is checked this often anyway, in case a revocation never arrived.
const RECHECK_EVERY: Duration = Duration::from_secs(60);

/// How long stopping waits for the plugins' sockets.
const STOP_WITHIN: Duration = Duration::from_secs(3);

/// What a plugin may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    /// Add devices of its own to the user's device list, and take commands for them.
    Devices,
    /// Get addresses that play the user's episodes.
    Playback,
    /// Report how far the user listened.
    Progress,
    /// Read what plays next.
    Queue,
    /// Show settings and actions in the user's apps.
    Interface,
}

impl Scope {
    pub const ALL: [Scope; 5] = [Scope::Devices, Scope::Playback, Scope::Progress, Scope::Queue, Scope::Interface];

    pub fn as_str(self) -> &'static str {
        match self {
            Scope::Devices => "devices",
            Scope::Playback => "playback",
            Scope::Progress => "progress",
            Scope::Queue => "queue",
            Scope::Interface => "interface",
        }
    }

    pub fn parse(name: &str) -> Option<Scope> {
        Self::ALL.into_iter().find(|s| s.as_str() == name)
    }
}

/// The plugin behind a request. It acts for `user_id` and nobody else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginCaller {
    pub plugin_id: i32,
    pub user_id: i32,
    pub name: String,
}

// ---- Requests ----

/// The plugin whose token the request carries, if it has `scope`.
pub async fn authorize(state: &AppState, headers: &HeaderMap, scope: Scope) -> AppResult<PluginCaller> {
    let (caller, scopes) = identify(state, headers).await?;
    if !scopes.contains(&scope) {
        return Err(AppError::forbidden(format!("This plugin doesn't have the \"{}\" scope", scope.as_str())));
    }
    Ok(caller)
}

/// The plugin whose token the request carries and its scopes, whichever they are.
pub async fn identify(state: &AppState, headers: &HeaderMap) -> AppResult<(PluginCaller, Vec<Scope>)> {
    demo::ensure_allowed(state)?;
    let token = bearer(headers).ok_or_else(|| AppError::unauthorized("Missing plugin token"))?;
    let hash = token_hash(token).ok_or_else(|| AppError::unauthorized("Invalid plugin token"))?;
    let owner = db::by_token_hash(&state.db_pool, &hash)
        .await?
        .ok_or_else(|| AppError::unauthorized("Invalid plugin token"))?;
    if !db::enabled(&state.db_pool).await? {
        return Err(AppError::forbidden("Plugins are turned off on this server"));
    }

    let now = Utc::now().naive_utc();
    let stale = now - SEEN_EVERY;
    if owner.last_seen.is_none_or(|t| t < stale) {
        if let Err(e) = db::seen(&state.db_pool, owner.id, now, stale).await {
            tracing::warn!("Noting that plugin {} was seen failed: {}", owner.id, e);
        }
    }
    Ok((PluginCaller { plugin_id: owner.id, user_id: owner.user_id, name: owner.name }, owner.scopes))
}

/// The token in the request's only `Authorization: Bearer` header.
fn bearer(headers: &HeaderMap) -> Option<&str> {
    let mut values = headers.get_all(AUTHORIZATION).iter();
    let value = values.next()?.to_str().ok()?;
    if values.next().is_some() {
        return None;
    }
    let (scheme, token) = value.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then(|| token.trim())
}

/// What's stored for a token; `None` if it can't be one.
fn token_hash(token: &str) -> Option<String> {
    let secret = token.strip_prefix(TOKEN_PREFIX)?;
    let valid = secret.len() == TOKEN_BYTES * 2 && secret.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    valid.then(|| hex::encode(Sha256::digest(token.as_bytes())))
}

fn new_token() -> AppResult<String> {
    let mut secret = [0u8; TOKEN_BYTES];
    SysRng.try_fill_bytes(&mut secret).map_err(|e| AppError::internal(format!("No randomness for a token: {e}")))?;
    Ok(format!("{TOKEN_PREFIX}{}", hex::encode(secret)))
}

/// Whether plugins are on. They never are on a demo.
pub async fn enabled(state: &AppState) -> AppResult<bool> {
    Ok(!state.config.demo.enabled && db::enabled(&state.db_pool).await?)
}

/// Whether the plugin's token exists and plugins are on.
pub async fn is_active(state: &AppState, plugin_id: i32) -> AppResult<bool> {
    Ok(active_owner(state, plugin_id).await?.is_some())
}

async fn active_owner(state: &AppState, plugin_id: i32) -> AppResult<Option<i32>> {
    if !enabled(state).await? {
        return Ok(None);
    }
    db::owner(&state.db_pool, plugin_id).await
}

/// Whether the plugin may still act for `user_id`. After a restored backup its id can be another
/// user's plugin.
pub async fn is_active_for(state: &AppState, plugin_id: i32, user_id: i32) -> AppResult<bool> {
    Ok(active_owner(state, plugin_id).await? == Some(user_id))
}

// ---- Management ----

/// Turn plugins on or off for the whole server.
pub async fn set_enabled(state: &AppState, enabled: bool) -> AppResult<()> {
    db::set_enabled(&state.db_pool, enabled).await?;
    if !enabled {
        announce(state, Revocation::Recheck).await;
    }
    Ok(())
}

/// Create a plugin for `user_id`. The token is returned here and never again.
pub async fn create(state: &AppState, user_id: i32, name: &str, scopes: &[Scope]) -> AppResult<(Plugin, String)> {
    demo::ensure_allowed(state)?;
    if user_id <= 1 {
        return Err(AppError::forbidden("The server's own account can't have plugins"));
    }
    if !db::enabled(&state.db_pool).await? {
        return Err(AppError::forbidden("Plugins are turned off on this server"));
    }
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS || name.chars().any(char::is_control) {
        return Err(AppError::bad_request(format!("A plugin needs a name of 1 to {MAX_NAME_CHARS} characters")));
    }
    let mut scopes = scopes.to_vec();
    scopes.sort();
    scopes.dedup();
    if scopes.is_empty() {
        return Err(AppError::bad_request("A plugin needs at least one scope"));
    }

    // One at a time, so requests racing each other can't pass the limit.
    let _turn = state.plugins.creating.lock().await;
    if db::count(&state.db_pool, user_id).await? >= MAX_PER_USER {
        return Err(AppError::conflict(format!("You can have at most {MAX_PER_USER} plugins")));
    }
    let token = new_token()?;
    let hash = token_hash(&token).ok_or_else(|| AppError::internal("Made an unusable plugin token"))?;
    db::insert(&state.db_pool, user_id, name, &hash, &scopes, Utc::now().naive_utc()).await?;
    let id = db::by_token_hash(&state.db_pool, &hash).await?.map(|p| p.id);
    let plugin = db::list(&state.db_pool, Some(user_id)).await?.into_iter().find(|p| Some(p.id) == id);
    let plugin = plugin.ok_or_else(|| AppError::internal("The new plugin is missing"))?;
    tracing::info!("User {} created plugin {}", user_id, plugin.id);
    Ok((plugin, token))
}

/// Revoke a plugin: `only_of`'s own, or anyone's. Whether there was one.
pub async fn revoke(state: &AppState, plugin_id: i32, only_of: Option<i32>) -> AppResult<bool> {
    let Some(owner) = db::owner(&state.db_pool, plugin_id).await? else { return Ok(false) };
    if only_of.is_some_and(|user_id| user_id != owner) || !db::delete(&state.db_pool, plugin_id).await? {
        return Ok(false);
    }
    announce(state, Revocation::Plugin(plugin_id)).await;
    tracing::info!("Plugin {} of user {} was revoked", plugin_id, owner);
    Ok(true)
}

/// Plugins may have gone some other way (their user was deleted, a backup was restored): have
/// every live connection check.
pub async fn recheck(state: &AppState) {
    announce(state, Revocation::Recheck).await;
}

// ---- Revocation, on every replica ----

const CHANNEL: &str = "plugins:revoked";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Revocation {
    /// This plugin's token is gone.
    Plugin(i32),
    /// Any plugin may be gone, or all of them: ask [`is_active`].
    Recheck,
}

#[derive(Serialize, Deserialize)]
struct BridgeMsg {
    instance_id: String,
    revocation: Revocation,
}

/// Plugin state this process keeps.
#[derive(Clone)]
pub struct PluginHub {
    revoked: broadcast::Sender<Revocation>,
    bridged: Arc<AtomicBool>,
    creating: Arc<Mutex<()>>,
    stopping: CancellationToken,
    /// Shared by the open sockets.
    open: Arc<RwLock<()>>,
}

impl Default for PluginHub {
    fn default() -> Self {
        Self { revoked: broadcast::channel(64).0, bridged: Default::default(), creating: Default::default(), stopping: Default::default(), open: Default::default() }
    }
}

impl PluginHub {
    /// The server stops: end what plugins hold open, and give their sockets a moment to say so.
    pub async fn stop(&self) {
        self.stopping.cancel();
        let _ = tokio::time::timeout(STOP_WITHIN, self.open.write()).await;
    }

    /// Returns once the server stops.
    pub async fn stopped(&self) {
        self.stopping.cancelled().await;
    }

    /// Held by an open socket. `None` when the server is stopping.
    pub fn hold(&self) -> Option<OwnedRwLockReadGuard<()>> {
        self.open.clone().try_read_owned().ok()
    }
}

/// Revocations from now on, whichever replica they're made on. Check [`is_active`] after calling
/// this, and again if the receiver lagged; [`until_revoked`] does both.
pub fn revocations(state: &AppState) -> broadcast::Receiver<Revocation> {
    let receiver = state.plugins.revoked.subscribe();
    // The first listener starts the bridge, so a server without plugins never has one.
    if state.redis_client.is_shared() && !state.plugins.bridged.swap(true, Ordering::SeqCst) {
        spawn_bridge(state.clone());
    }
    receiver
}

/// Returns once `caller` may not go on: its token was revoked, its user deleted, or plugins were
/// turned off. Run it next to whatever a plugin keeps open, and stop that when it returns.
pub async fn until_revoked(state: &AppState, caller: &PluginCaller) {
    let mut revoked = revocations(state);
    loop {
        // When it can't be checked, the plugin has to come back and sign in again.
        if active_owner(state, caller.plugin_id).await.ok().flatten() != Some(caller.user_id) {
            return;
        }
        let recheck = async {
            loop {
                match revoked.recv().await {
                    Ok(Revocation::Plugin(id)) if id != caller.plugin_id => {}
                    // Known without asking, so nothing more is sent.
                    Ok(Revocation::Plugin(_)) => return true,
                    _ => return false,
                }
            }
        };
        if tokio::time::timeout(RECHECK_EVERY, recheck).await.unwrap_or(false) {
            return;
        }
    }
}

async fn announce(state: &AppState, revocation: Revocation) {
    let _ = state.plugins.revoked.send(revocation);
    let msg = BridgeMsg { instance_id: state.instance_id.to_string(), revocation };
    let Ok(payload) = serde_json::to_string(&msg) else { return };
    if let Err(e) = state.redis_client.publish(CHANNEL, &payload).await {
        tracing::warn!("Telling other replicas about a revoked plugin failed: {}", e);
    }
}

fn spawn_bridge(state: AppState) {
    tokio::spawn(async move {
        loop {
            if let Err(e) = run_bridge(&state).await {
                tracing::warn!("plugin revocation bridge stopped ({e}); retrying in 5s");
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });
}

async fn run_bridge(state: &AppState) -> AppResult<()> {
    let mut pubsub = state.redis_client.get_pubsub().await?;
    pubsub.subscribe(CHANNEL).await?;
    // Something may have been revoked elsewhere before this was listening.
    let _ = state.plugins.revoked.send(Revocation::Recheck);
    let mut messages = pubsub.on_message();
    while let Some(msg) = messages.next().await {
        let Some(msg) = msg.get_payload::<String>().ok().and_then(|p| serde_json::from_str::<BridgeMsg>(&p).ok()) else {
            continue;
        };
        // Its own were handled when they were made.
        if msg.instance_id != *state.instance_id {
            let _ = state.plugins.revoked.send(msg.revocation);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_random_and_only_whole_ones_hash() {
        let (a, b) = (new_token().unwrap(), new_token().unwrap());
        assert_ne!(a, b);
        assert_eq!(a.len(), 68);
        let hash = token_hash(&a).unwrap();
        assert_eq!(hash.len(), 64);
        assert!(!a.contains(&hash));
        for bad in ["", "ppl_", &a[4..], &a[..67], &format!("{a}0"), &a.to_uppercase(), &format!("ppl_{}", "g".repeat(64))] {
            assert_eq!(token_hash(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_token_comes_only_from_one_bearer_header() {
        let with = |values: &[&str]| {
            let mut h = HeaderMap::new();
            for v in values {
                h.append(AUTHORIZATION, v.parse().unwrap());
            }
            bearer(&h).map(str::to_string)
        };
        assert_eq!(with(&["Bearer ppl_x"]).as_deref(), Some("ppl_x"));
        assert_eq!(with(&["bearer ppl_x"]).as_deref(), Some("ppl_x"));
        for refused in [&[][..], &["ppl_x"], &["Basic ppl_x"], &["Bearer"], &["Bearer ppl_x", "Bearer ppl_y"]] {
            assert_eq!(with(refused), None, "{refused:?}");
        }
    }

    #[test]
    fn scopes_are_stored_by_name() {
        for scope in Scope::ALL {
            assert_eq!(Scope::parse(scope.as_str()), Some(scope));
            assert_eq!(serde_json::to_value(scope).unwrap(), scope.as_str());
        }
        assert_eq!(db::parse_scopes("queue,admin,devices"), [Scope::Queue, Scope::Devices]);
    }
}
