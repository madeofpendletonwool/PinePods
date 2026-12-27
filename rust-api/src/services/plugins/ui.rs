//! What plugins show in their user's apps, and the settings the user entered there.
//!
//! The values are stored encrypted, all of them: an address can have a password in it too. Only
//! the plugin itself is told a secret.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::describe::{Action, Bad, Interface, Problem, Setting, SettingType, State, Status, Values};
use super::{db, PluginCaller};
use crate::{
    error::{AppError, AppResult},
    AppState,
};
use std::collections::BTreeMap;

/// One plugin's interface with the user's values.
struct Stored {
    interface: Interface,
    values: Values,
    revision: i32,
}

/// A plugin as an app draws it.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PluginInterfaceView {
    pub id: i32,
    /// The name its user gave it. Everything else is from the plugin: show it as plain text, under
    /// this name.
    pub name: String,
    pub description: Option<String>,
    /// It has a connection open, so it can do its actions.
    pub connected: bool,
    pub status: Option<Status>,
    pub has_settings: bool,
    pub actions: Vec<Action>,
}

/// A setting with its value.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PluginSettingView {
    #[serde(flatten)]
    pub setting: Setting,
    /// The user's value, else the default, else `null`. A secret has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    /// For a secret: whether there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_set: Option<bool>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PluginSettings {
    pub settings: Vec<PluginSettingView>,
}

impl PluginSettings {
    fn of(stored: Stored) -> Self {
        let Stored { interface, values, .. } = stored;
        let view = |setting: Setting| {
            let secret = setting.kind == SettingType::Secret;
            let value = (!secret).then(|| setting.effective(&values));
            PluginSettingView { is_set: secret.then(|| values.contains_key(&setting.key)), value, setting }
        };
        PluginSettings { settings: interface.settings.into_iter().map(view).collect() }
    }
}

/// Settings that weren't saved, and why.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct InvalidPluginSettings {
    /// `invalid_settings`
    pub error: String,
    /// What's wrong, by the setting's key.
    pub fields: BTreeMap<String, Problem>,
}

impl From<Bad> for AppError {
    fn from(Bad(problem): Bad) -> Self {
        AppError::bad_request(problem)
    }
}

fn read_interface(stored: Option<String>) -> AppResult<Option<Interface>> {
    stored.map(|json| serde_json::from_str(&json)).transpose().map_err(|_| AppError::internal("A stored plugin interface can't be read"))
}

/// The plugin's interface, empty if it never sent one. `None` when the user has no such plugin.
async fn load(state: &AppState, user_id: i32, plugin_id: i32) -> AppResult<Option<Stored>> {
    let Some(row) = db::shown(&state.db_pool, user_id, Some(plugin_id)).await?.pop() else { return Ok(None) };
    let values = match &row.setting_values {
        None => Values::new(),
        Some(encrypted) => match state.db_pool.decrypt_password(encrypted).await {
            Ok(json) => serde_json::from_str(&json).unwrap_or_default(),
            // Stored under another key, so nobody can read them any more: they have to be entered again.
            Err(AppError::Internal(_)) => {
                tracing::warn!("The settings of plugin {plugin_id} can't be decrypted");
                Values::new()
            }
            Err(e) => return Err(e),
        },
    };
    Ok(Some(Stored { interface: read_interface(row.interface)?.unwrap_or_default(), values, revision: row.revision }))
}

/// False if someone else changed it in the meantime.
async fn save(state: &AppState, plugin_id: i32, interface: &Interface, values: &Values, revision: i32) -> AppResult<bool> {
    let encrypted = match values.is_empty() {
        true => None,
        false => Some(state.db_pool.encrypt_password(&serde_json::to_string(values)?).await?),
    };
    db::set_shown(&state.db_pool, plugin_id, &serde_json::to_string(interface)?, encrypted.as_deref(), revision).await
}

const TRIES: usize = 10;

fn busy() -> AppError {
    AppError::conflict("The plugin's settings are being changed; try again")
}

fn gone() -> AppError {
    AppError::not_found("Plugin not found")
}

// ---- for the plugin ----

/// Replace what the plugin shows. Values of settings that keep their type are kept.
pub async fn describe(state: &AppState, caller: &PluginCaller, interface: Interface) -> AppResult<Interface> {
    for _ in 0..TRIES {
        let old = load(state, caller.user_id, caller.plugin_id).await?.ok_or_else(gone)?;
        let values = interface.keep(&old.interface, old.values);
        if save(state, caller.plugin_id, &interface, &values, old.revision).await? {
            return Ok(interface);
        }
    }
    Err(busy())
}

pub async fn report_status(state: &AppState, caller: &PluginCaller, status: &Status) -> AppResult<()> {
    db::set_status(&state.db_pool, caller.plugin_id, status.state.as_str(), &status.text).await
}

/// Every setting's value, secrets too: the user's, else the default, else null.
pub async fn values(state: &AppState, caller: &PluginCaller) -> AppResult<Values> {
    let Stored { interface, values, .. } = load(state, caller.user_id, caller.plugin_id).await?.ok_or_else(gone)?;
    Ok(interface.settings.iter().map(|s| (s.key.clone(), s.effective(&values))).collect())
}

// ---- for its user ----

/// The user's plugins that have an interface.
pub async fn interfaces(state: &AppState, user_id: i32) -> AppResult<Vec<PluginInterfaceView>> {
    let mut views = Vec::new();
    for row in db::shown(&state.db_pool, user_id, None).await? {
        let Some(interface) = read_interface(row.interface)? else { continue };
        let status = row.state.as_deref().and_then(State::parse).map(|state| Status { state, text: row.status.unwrap_or_default() });
        views.push(PluginInterfaceView {
            id: row.id,
            name: row.name,
            description: interface.description,
            connected: crate::handlers::plugin_devices::is_connected(state, row.id).await,
            status,
            has_settings: !interface.settings.is_empty(),
            actions: interface.actions,
        });
    }
    Ok(views)
}

/// `None` when the user has no such plugin.
pub async fn settings(state: &AppState, user_id: i32, plugin_id: i32) -> AppResult<Option<PluginSettings>> {
    Ok(load(state, user_id, plugin_id).await?.map(PluginSettings::of))
}

pub enum Changed {
    /// The settings after it, and whether any is different now.
    Saved(PluginSettings, bool),
    Invalid(BTreeMap<String, Problem>),
}

/// Change some of the settings. `None` when the user has no such plugin.
pub async fn change(state: &AppState, user_id: i32, plugin_id: i32, changes: &Map<String, Value>) -> AppResult<Option<Changed>> {
    for _ in 0..TRIES {
        let Some(old) = load(state, user_id, plugin_id).await? else { return Ok(None) };
        let values = match old.interface.apply(&old.values, changes) {
            Ok(values) => values,
            Err(problems) => return Ok(Some(Changed::Invalid(problems))),
        };
        let changed = values != old.values;
        if !changed || save(state, plugin_id, &old.interface, &values, old.revision).await? {
            return Ok(Some(Changed::Saved(PluginSettings::of(Stored { values, ..old }), changed)));
        }
    }
    Err(busy())
}

/// An action of the user's plugin. `None` when there's no such plugin or action.
pub async fn action(state: &AppState, user_id: i32, plugin_id: i32, id: &str) -> AppResult<Option<Action>> {
    let Some(row) = db::shown(&state.db_pool, user_id, Some(plugin_id)).await?.pop() else { return Ok(None) };
    Ok(read_interface(row.interface)?.unwrap_or_default().actions.into_iter().find(|a| a.id == id))
}
