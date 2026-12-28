//! Plugins and their tokens (`/api/data/plugins`).

use super::setting_reqs::sync_send;
use anyhow::Error;
use gloo_net::http::Request;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;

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

// What plugins describe of themselves, for the app to draw.

/// A list from a plugin, without the entries this app can't read.
pub(crate) fn readable<'de, D: Deserializer<'de>, T: DeserializeOwned>(deserializer: D) -> Result<Vec<T>, D::Error> {
    let list = Option::<Vec<Value>>::deserialize(deserializer)?.unwrap_or_default();
    Ok(list.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct PluginInterface {
    pub id: i32,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub connected: bool,
    #[serde(default)]
    pub status: Option<PluginStatus>,
    #[serde(default)]
    pub has_settings: bool,
    #[serde(default, deserialize_with = "readable")]
    pub actions: Vec<PluginAction>,
}

impl PluginInterface {
    /// The actions it offers for `place`.
    pub fn actions_for<'a>(&'a self, place: &'a str) -> impl Iterator<Item = &'a PluginAction> {
        self.actions.iter().filter(move |a| a.places.iter().any(|p| p == place))
    }
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct PluginStatus {
    pub state: String,
    #[serde(default)]
    pub text: String,
}

#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct PluginAction {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub icon: Option<String>,
    pub places: Vec<String>,
    /// What to ask before doing it.
    #[serde(default)]
    pub confirm: Option<String>,
}

#[derive(Deserialize, Serialize, Debug, PartialEq, Clone)]
pub struct Choice {
    pub value: String,
    pub label: String,
}

/// One field of a plugin's settings.
#[derive(Deserialize, Debug, PartialEq, Clone)]
pub struct PluginSetting {
    pub key: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub label: String,
    #[serde(default)]
    pub help: Option<String>,
    #[serde(default)]
    pub placeholder: Option<String>,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    #[serde(default)]
    pub step: Option<f64>,
    #[serde(default, deserialize_with = "readable")]
    pub options: Vec<Choice>,
    #[serde(default)]
    pub value: Option<Value>,
    /// Secrets only say whether there is one.
    #[serde(default)]
    pub is_set: bool,
}

#[derive(Deserialize)]
struct Interfaces {
    #[serde(default, deserialize_with = "readable")]
    plugins: Vec<PluginInterface>,
}

#[derive(Deserialize)]
struct Settings {
    #[serde(default, deserialize_with = "readable")]
    settings: Vec<PluginSetting>,
}

/// Why settings weren't saved.
#[derive(Debug)]
pub enum SettingsRefused {
    /// The code for each field that isn't right.
    Fields(HashMap<String, String>),
    Other(String),
}

/// What an action is done to.
#[derive(Serialize, Debug, PartialEq, Clone, Copy)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ActionTarget {
    Episode { episode_id: i32, is_youtube: bool },
    Podcast { podcast_id: i32 },
    Settings,
}

impl ActionTarget {
    /// The place actions for it are offered in.
    pub fn place(&self) -> &'static str {
        match self {
            ActionTarget::Episode { .. } => "episode",
            ActionTarget::Podcast { .. } => "podcast",
            ActionTarget::Settings => "settings",
        }
    }
}

#[derive(Deserialize, Debug, PartialEq, Clone, Default)]
pub struct ActionOutcome {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

pub async fn call_get_plugin_interfaces(server_name: &str, api_key: &str) -> Result<Vec<PluginInterface>, Error> {
    let url = format!("{}/api/data/plugins/interfaces", server_name);
    let found: Interfaces = sync_send(Request::get(&url).header("Api-Key", api_key).build()).await?;
    Ok(found.plugins)
}

pub async fn call_get_plugin_settings(server_name: &str, api_key: &str, id: i32) -> Result<Vec<PluginSetting>, Error> {
    let url = format!("{}/api/data/plugins/{}/settings", server_name, id);
    let found: Settings = sync_send(Request::get(&url).header("Api-Key", api_key).build()).await?;
    Ok(found.settings)
}

/// Saves `values`; settings that aren't in it stay as they are.
pub async fn call_save_plugin_settings(
    server_name: &str,
    api_key: &str,
    id: i32,
    values: &HashMap<String, Value>,
) -> Result<Vec<PluginSetting>, SettingsRefused> {
    let other = |e: gloo_net::Error| SettingsRefused::Other(e.to_string());
    let url = format!("{}/api/data/plugins/{}/settings", server_name, id);
    let request = Request::put(&url).header("Api-Key", api_key).json(&json!({ "values": values })).map_err(other)?;
    let response = request.send().await.map_err(other)?;
    if response.ok() {
        return Ok(response.json::<Settings>().await.map_err(other)?.settings);
    }
    let status = response.status();
    let body = response.json::<Value>().await.unwrap_or_default();
    match body.get("fields").and_then(|f| serde_json::from_value(f.clone()).ok()) {
        Some(fields) => Err(SettingsRefused::Fields(fields)),
        None => {
            let said = ["detail", "message", "error"].iter().find_map(|k| body.get(k).and_then(Value::as_str));
            Err(SettingsRefused::Other(said.map_or_else(|| format!("HTTP {status}"), str::to_string)))
        }
    }
}

/// Has a plugin do one of its actions. Can take a while: the plugin answers.
pub async fn call_plugin_action(server_name: &str, api_key: &str, id: i32, action: &str, target: ActionTarget) -> ActionOutcome {
    let failed = |reason: &str| ActionOutcome { reason: Some(reason.to_string()), ..Default::default() };
    let url = format!("{}/api/data/plugins/{}/actions/{}", server_name, id, action);
    let Ok(request) = Request::post(&url).header("Api-Key", api_key).json(&json!({ "target": target })) else {
        return failed("failed");
    };
    match request.send().await {
        Ok(response) if response.ok() => response.json().await.unwrap_or_else(|_| failed("failed")),
        Ok(response) => failed(match response.status() {
            404 => "gone",
            429 => "too_many",
            _ => "failed",
        }),
        Err(_) => failed("failed"),
    }
}
