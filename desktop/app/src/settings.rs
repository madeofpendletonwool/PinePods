//! Settings that belong to this computer rather than the account: language, volume,
//! skip lengths. Account settings (theme, for one) live on the server.

use std::path::PathBuf;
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
    /// How the Podcasts page is sorted, by name; `None` is alphabetical.
    pub podcast_sort: Option<String>,
    /// The Podcasts page only lists favorites.
    pub only_favorites: bool,
    /// Tell about new episodes, and about finished downloads, through the system.
    pub notify_new_episodes: bool,
    pub notify_downloads: bool,
    /// Where downloads go; `None` is the app's own folder.
    pub downloads_folder: Option<PathBuf>,
    /// The folder downloads are still in, to move them from at the next start.
    pub downloads_moving_from: Option<PathBuf>,
    /// Whether it's been said that closing the window leaves the app running.
    pub told_about_tray: bool,
    /// Look for a new release at startup (release builds only).
    pub check_for_updates: bool,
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
            podcast_sort: None,
            only_favorites: false,
            notify_new_episodes: false,
            notify_downloads: false,
            downloads_folder: None,
            downloads_moving_from: None,
            told_about_tray: false,
            check_for_updates: true,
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

    /// Points downloads at the chosen folder, moving the ones made before. Files that
    /// can't be moved keep downloads where they were.
    pub fn apply_downloads_folder(&mut self) {
        paths::set_downloads_dir(self.downloads_folder.clone());
        let Some(from) = self.downloads_moving_from.take() else {
            return;
        };
        if from.is_dir() {
            let moved = paths::downloads_dir().and_then(|to| {
                if to == from {
                    return Ok(());
                }
                paths::move_contents(&from, &to)
            });
            if let Err(e) = moved {
                tracing::warn!("couldn't move the downloads: {e}");
                self.downloads_folder = Some(from);
                paths::set_downloads_dir(self.downloads_folder.clone());
            }
        }
        self.save();
    }

    /// Changes the settings and saves them.
    pub fn update(cx: &mut App, edit: impl FnOnce(&mut Settings)) {
        let settings = cx.global_mut::<Settings>();
        let skips = (settings.skip_forward_secs, settings.skip_back_secs);
        edit(settings);
        settings.save();
        if skips != (settings.skip_forward_secs, settings.skip_back_secs) {
            settings.apply_skips();
        }
    }

    /// The system's skip keys and Control Center buttons follow the skip lengths.
    pub fn apply_skips(&self) {
        pinepods_core::mediakeys::set_skip(self.skip_forward(), self.skip_back());
    }
}
