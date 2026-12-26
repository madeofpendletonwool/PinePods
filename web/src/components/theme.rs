//! Which theme is shown: one fixed theme, or a light and a dark one that follow the system.
//!
//! The account's choice lives on the server. The colours it resolves to are cached in this
//! browser, so `static/theme_boot.js` can draw the right theme before the app has loaded and
//! before anyone signs in. A switch by the system only changes what's drawn, never the choice.

use crate::components::theme_palettes::{Theme, THEMES};
use crate::requests::setting_reqs::{call_get_custom_themes, call_get_theme, CustomTheme, ThemeSettings};
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::collections::BTreeMap;
use wasm_bindgen::prelude::*;

pub const DEFAULT_THEME: &str = "Nordic";
pub const DEFAULT_LIGHT_THEME: &str = "Nordic Light";

const CACHE_KEY: &str = "theme_cache";
/// The fixed theme's name, all that earlier versions stored.
const NAME_KEY: &str = "selected_theme";

/// A theme's name and colours, ready to draw.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Look {
    pub name: String,
    pub dark: bool,
    pub vars: BTreeMap<String, String>,
}

/// What this browser remembers. `theme_boot.js` reads it too.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThemeCache {
    pub settings: ThemeSettings,
    pub fixed: Look,
    pub light: Look,
    pub dark: Look,
}

impl ThemeCache {
    /// Resolve `settings` to colours. Themes the user made come from `custom`, or from
    /// `previous` when they couldn't be fetched.
    pub fn new(settings: ThemeSettings, custom: &[CustomTheme], previous: Option<&ThemeCache>) -> Self {
        let find = |name: &str| -> Option<Look> {
            builtin(name)
                .map(Look::from)
                .or_else(|| custom.iter().find(|c| c.name == name).map(Look::from))
                .or_else(|| previous?.looks().into_iter().find(|l| l.name == name).cloned())
        };
        let resolve = |name: &str, fallback: &str| {
            find(name).unwrap_or_else(|| Look::from(builtin(fallback).expect("a built-in theme")))
        };
        let fixed = resolve(&settings.theme, DEFAULT_THEME);
        let light = resolve(&settings.light_or_default(&fixed), DEFAULT_LIGHT_THEME);
        let dark = resolve(&settings.dark_or_default(&fixed), DEFAULT_THEME);
        Self { settings, fixed, light, dark }
    }

    fn looks(&self) -> [&Look; 3] {
        [&self.fixed, &self.light, &self.dark]
    }

    /// The look to draw while the system is in dark (or light) mode.
    pub fn active(&self, system_dark: bool) -> &Look {
        match (self.settings.matches_system(), system_dark) {
            (false, _) => &self.fixed,
            (true, true) => &self.dark,
            (true, false) => &self.light,
        }
    }
}

impl ThemeSettings {
    pub fn matches_system(&self) -> bool {
        self.match_system.unwrap_or(false)
    }

    /// The light theme, or a sensible one while none was chosen: the fixed theme if it's light.
    pub fn light_or_default(&self, fixed: &Look) -> String {
        let fallback = if fixed.dark { DEFAULT_LIGHT_THEME } else { &fixed.name };
        self.light_theme.clone().unwrap_or_else(|| fallback.to_string())
    }

    pub fn dark_or_default(&self, fixed: &Look) -> String {
        let fallback = if fixed.dark { &fixed.name } else { DEFAULT_THEME };
        self.dark_theme.clone().unwrap_or_else(|| fallback.to_string())
    }

    /// Fill in what an older server doesn't know about from this browser's own choice.
    pub fn or_local(mut self, local: Option<&ThemeSettings>) -> Self {
        if let (None, Some(local)) = (self.match_system, local) {
            self.match_system = local.match_system;
            self.light_theme = local.light_theme.clone();
            self.dark_theme = local.dark_theme.clone();
        }
        self
    }
}

pub fn builtin(name: &str) -> Option<&'static Theme> {
    THEMES.iter().find(|t| t.name == name)
}

impl From<&Theme> for Look {
    fn from(theme: &Theme) -> Self {
        let vars = theme.vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Self { name: theme.name.to_string(), dark: theme.dark, vars: with_derived(vars) }
    }
}

impl From<&CustomTheme> for Look {
    fn from(c: &CustomTheme) -> Self {
        let vars = [
            ("--background-color", &c.background_color),
            ("--button-color", &c.button_color),
            ("--container-button-color", &c.container_button_color),
            ("--button-text-color", &c.button_text_color),
            ("--text-color", &c.text_color),
            ("--text-secondary-color", &c.text_secondary_color),
            ("--border-color", &c.border_color),
            ("--accent-color", &c.accent_color),
            ("--prog-bar-color", &c.prog_bar_color),
            ("--error-color", &c.error_color),
            ("--bonus-color", &c.bonus_color),
            ("--secondary-background", &c.secondary_background),
            ("--container-background", &c.container_background),
            ("--standout-color", &c.standout_color),
            ("--hover-color", &c.hover_color),
            ("--link-color", &c.link_color),
            ("--thumb-color", &c.thumb_color),
            ("--unfilled-color", &c.unfilled_color),
            ("--check-box-color", &c.check_box_color),
        ];
        let vars = vars.into_iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
        Self { name: c.name.clone(), dark: is_dark(&c.background_color), vars: with_derived(vars) }
    }
}

fn with_derived(mut vars: BTreeMap<String, String>) -> BTreeMap<String, String> {
    let surface = |name: &str| vars.get(name).cloned().unwrap_or_default();
    let success = success_color(&surface("--container-background"), &surface("--background-color"));
    vars.insert("--success-color".to_string(), success.to_string());
    vars
}

/// The green for "Completed" and other success text: the first that reads clearly on both the
/// cards and the page, or else the best one on the cards.
fn success_color(card: &str, page: &str) -> &'static str {
    const GREENS: [&str; 4] = ["#00cc00", "#0b6e2b", "#7dff7d", "#001500"];
    let on = |green: &str, surface: &str| contrast(green, surface).unwrap_or(0.0);
    GREENS
        .into_iter()
        .find(|g| on(g, card) >= 4.5 && on(g, page) >= 4.5)
        .or_else(|| GREENS.into_iter().max_by(|a, b| on(a, card).total_cmp(&on(b, card))))
        .unwrap_or(GREENS[0])
}

/// WCAG relative luminance of a `#rrggbb` colour.
pub fn luminance(hex: &str) -> Option<f64> {
    let hex = hex.trim().strip_prefix('#').filter(|h| h.len() == 6 && h.is_ascii())?;
    let channel = |at: usize| {
        let c = u8::from_str_radix(&hex[at..at + 2], 16).ok()? as f64 / 255.0;
        Some(if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) })
    };
    Some(0.2126 * channel(0)? + 0.7152 * channel(2)? + 0.0722 * channel(4)?)
}

pub fn contrast(a: &str, b: &str) -> Option<f64> {
    let (a, b) = (luminance(a)?, luminance(b)?);
    Some((a.max(b) + 0.05) / (a.min(b) + 0.05))
}

/// Whether a background is dark: white text reads better on it than black.
pub fn is_dark(background: &str) -> bool {
    luminance(background).map_or(true, |l| l < 0.179)
}

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

fn system_query() -> Option<web_sys::MediaQueryList> {
    web_sys::window()?.match_media("(prefers-color-scheme: dark)").ok().flatten()
}

/// The choice remembered by this browser, including one stored by an earlier version.
pub fn cached() -> Option<ThemeCache> {
    let storage = storage()?;
    let cache = storage
        .get_item(CACHE_KEY)
        .ok()
        .flatten()
        .and_then(|json| serde_json::from_str::<ThemeCache>(&json).ok());
    cache.or_else(|| {
        let theme = storage.get_item(NAME_KEY).ok().flatten()?;
        Some(ThemeCache::new(ThemeSettings { theme, ..Default::default() }, &[], None))
    })
}

fn draw(look: &Look) {
    let Some(document) = web_sys::window().and_then(|w| w.document()) else { return };
    if let Some(root) = document.document_element().and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok()) {
        for (name, value) in &look.vars {
            let _ = root.style().set_property(name, value);
        }
    }
    if let (Ok(Some(meta)), Some(color)) =
        (document.query_selector("meta[name=\"theme-color\"]"), look.vars.get("--background-color"))
    {
        let _ = meta.set_attribute("content", color);
    }
}

fn draw_cached() {
    let cache = cached()
        .unwrap_or_else(|| ThemeCache::new(ThemeSettings { theme: DEFAULT_THEME.into(), ..Default::default() }, &[], None));
    draw(cache.active(system_query().is_some_and(|q| q.matches())));
}

/// Draw the remembered theme and follow the system from then on.
pub fn start() {
    draw_cached();
    thread_local!(static LISTENING: Cell<bool> = const { Cell::new(false) });
    if LISTENING.replace(true) {
        return;
    }
    if let Some(query) = system_query() {
        let on_change = Closure::<dyn FnMut()>::new(draw_cached);
        let _ = query.add_event_listener_with_callback("change", on_change.as_ref().unchecked_ref());
        on_change.forget();
    }
}

/// Remember `settings` in this browser and draw them.
pub fn apply(settings: ThemeSettings, custom: &[CustomTheme]) {
    let previous = cached();
    let settings = settings.or_local(previous.as_ref().map(|p| &p.settings));
    let cache = ThemeCache::new(settings, custom, previous.as_ref());
    if let Some(storage) = storage() {
        if let Ok(json) = serde_json::to_string(&cache) {
            let _ = storage.set_item(CACHE_KEY, &json);
        }
        let _ = storage.set_item(NAME_KEY, &cache.settings.theme);
    }
    draw_cached();
}

/// Load the account's choice and draw it. On failure the remembered theme stays.
pub async fn sync(server_name: String, api_key: String, user_id: i32) {
    let Ok(settings) = call_get_theme(server_name.clone(), api_key.clone(), &user_id).await else { return };
    let names = [Some(&settings.theme), settings.light_theme.as_ref(), settings.dark_theme.as_ref()];
    let custom = if names.into_iter().flatten().any(|n| builtin(n).is_none()) {
        call_get_custom_themes(&server_name, &api_key, user_id).await.unwrap_or_default()
    } else {
        Vec::new()
    };
    apply(settings, &custom);
}

/// What sign-out keeps, so the sign-in page looks the same.
pub fn keep_through<R>(clear: impl FnOnce() -> R) -> R {
    let kept = storage().map(|s| [CACHE_KEY, NAME_KEY].map(|k| (k, s.get_item(k).ok().flatten())));
    let result = clear();
    if let (Some(storage), Some(kept)) = (storage(), kept) {
        for (key, value) in kept {
            if let Some(value) = value {
                let _ = storage.set_item(key, &value);
            }
        }
    }
    result
}
