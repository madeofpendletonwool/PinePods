//! Plugins and their tokens (`/api/data/plugins`).

use super::setting_reqs::sync_send;
use anyhow::Error;
use gloo_net::http::Request;
use serde::Deserialize;

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct Plugin {
    pub id: i32,
    pub name: String,
    pub scopes: Vec<String>,
    /// Times as the server writes them (RFC 3339).
    pub created: String,
    pub last_seen: Option<String>,
    pub username: String,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct PluginList {
    pub plugins: Vec<Plugin>,
}

/// The switch, and everyone's plugins.
#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct PluginAdmin {
    pub enabled: bool,
    pub plugins: Vec<Plugin>,
}

/// The only time the token is there. No `Debug`, so it can't end up in the console.
#[derive(Deserialize)]
pub struct CreatedPlugin {
    pub token: String,
}

pub async fn call_get_plugins(server_name: &str, api_key: &str) -> Result<PluginList, Error> {
    let url = format!("{}/api/data/plugins", server_name);
    sync_send(Request::get(&url).header("Api-Key", api_key).build()).await
}

pub async fn call_create_plugin(server_name: &str, api_key: &str, name: &str, scopes: &[&str]) -> Result<CreatedPlugin, Error> {
    let url = format!("{}/api/data/plugins", server_name);
    sync_send(Request::post(&url).header("Api-Key", api_key).json(&serde_json::json!({ "name": name, "scopes": scopes }))).await
}

pub async fn call_revoke_plugin(server_name: &str, api_key: &str, id: i32) -> Result<serde_json::Value, Error> {
    let url = format!("{}/api/data/plugins/{}", server_name, id);
    sync_send(Request::delete(&url).header("Api-Key", api_key).build()).await
}

pub async fn call_get_plugin_admin(server_name: &str, api_key: &str) -> Result<PluginAdmin, Error> {
    let url = format!("{}/api/data/plugins/admin", server_name);
    sync_send(Request::get(&url).header("Api-Key", api_key).build()).await
}

pub async fn call_set_plugins_enabled(server_name: &str, api_key: &str, enabled: bool) -> Result<PluginAdmin, Error> {
    let url = format!("{}/api/data/plugins/admin", server_name);
    sync_send(Request::put(&url).header("Api-Key", api_key).json(&serde_json::json!({ "enabled": enabled }))).await
}
