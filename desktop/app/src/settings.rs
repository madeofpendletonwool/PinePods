//! Settings that belong to this computer rather than the account: language, volume,
//! skip lengths. Account settings (theme, for one) live on the server.

use std::time::Duration;

use gpui_kit::{App, Global};
use pinepods_core::paths;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// `None` follows the system language.
    pub language: Option<String>,
    pub volume: f32,
    pub skip_forward_secs: u64,
    pub skip_back_secs: u64,
    pub media_keys: bool,
    pub sidebar_collapsed: bool,
    /// Remove an episode downloaded to this computer once it plays to the end.
    pub delete_downloads_after_playing: bool,
    /// Closing the window leaves the app running in the tray or dock.
    pub keep_playing_on_close: bool,
    /// Keep the interface still: no sliding, lifting or fading.
    pub reduce_motion: bool,
    /// The page to open on (a sidebar page's name); `None` reopens the last one.
    pub start_page: Option<String>,
    /// Sidebar pages left out of the sidebar, by name.
    pub hidden_pages: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: None,
            volume: 1.0,
            skip_forward_secs: 30,
            skip_back_secs: 15,
            media_keys: true,
            sidebar_collapsed: false,
            delete_downloads_after_playing: false,
            keep_playing_on_close: true,
            reduce_motion: false,
            start_page: None,
            hidden_pages: Vec::new(),
        }
    }
}

impl Global for Settings {}

const FILE: &str = "desktop-settings.json";

impl Settings {
    pub fn load() -> Self {
        let Ok(dir) = paths::config_dir() else {
            return Self::default();
        };
        match std::fs::read(dir.join(FILE)) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                tracing::warn!("couldn't read {FILE}, using defaults: {e}");
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    fn save(&self) {
        let result = paths::config_dir().and_then(|dir| {
            let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
            paths::write_private(&dir.join(FILE), &json)
        });
        if let Err(e) = result {
            tracing::warn!("couldn't save settings: {e}");
        }
    }

    pub fn skip_forward(&self) -> Duration {
        Duration::from_secs(self.skip_forward_secs)
    }

    pub fn skip_back(&self) -> Duration {
        Duration::from_secs(self.skip_back_secs)
    }

    /// Changes the settings and saves them.
    pub fn update(cx: &mut App, edit: impl FnOnce(&mut Settings)) {
        let settings = cx.global_mut::<Settings>();
        edit(settings);
        settings.save();
    }
}
