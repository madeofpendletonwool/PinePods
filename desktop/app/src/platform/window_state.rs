//! Where the window was and which page it showed, so the next launch opens the same
//! way. Kept apart from the settings: it changes on every move and resize.

use std::time::Duration;

use gpui_kit::*;
use pinepods_core::paths;
use serde::{Deserialize, Serialize};

const FILE: &str = "desktop-window.json";
pub const MIN_SIZE: (f32, f32) = (900., 600.);
const DEFAULT_SIZE: (f32, f32) = (1280., 820.);
/// Saving waits for the window to settle, so a drag writes once.
const SETTLE: Duration = Duration::from_millis(600);
/// How much of a saved window must still be on a display to put it back there.
const MIN_VISIBLE: (f32, f32) = (160., 80.);

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowState {
    /// The size and place when not maximized.
    pub bounds: Option<Rect>,
    pub maximized: bool,
    /// The sidebar page last open.
    pub page: Option<String>,
}

impl Global for WindowState {}

impl WindowState {
    pub fn load() -> Self {
        let Ok(dir) = paths::config_dir() else {
            return Self::default();
        };
        std::fs::read(dir.join(FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save(&self) {
        let result = paths::config_dir().and_then(|dir| {
            let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
            paths::write_private(&dir.join(FILE), &json)
        });
        if let Err(e) = result {
            tracing::warn!("couldn't save the window's place: {e}");
        }
    }
}

/// A copy signed in through `PINEPODS_SERVER` (development, screenshots) leaves the
/// saved place and page alone, as it does the saved session, so it doesn't change
/// how the everyday copy opens.
fn dev_run() -> bool {
    std::env::var_os("PINEPODS_SERVER").is_some()
}

fn update(cx: &mut App, edit: impl FnOnce(&mut WindowState)) {
    if dev_run() {
        return;
    }
    if !cx.has_global::<WindowState>() {
        cx.set_global(WindowState::default());
    }
    let state = cx.global_mut::<WindowState>();
    edit(state);
    state.save();
}

/// The page to open on, if one was saved.
pub fn last_page(cx: &App) -> Option<String> {
    cx.try_global::<WindowState>()?.page.clone()
}

pub fn remember_page(page: Option<&str>, cx: &mut App) {
    let Some(page) = page else { return };
    if last_page(cx).as_deref() == Some(page) {
        return;
    }
    update(cx, |s| s.page = Some(page.to_string()));
}

/// Where to open the window: where it was, if that's still on a display, else
/// centered on the main one.
pub fn restore(cx: &App) -> WindowBounds {
    // `PINEPODS_WINDOW=900x600` opens at that size, to check narrow layouts.
    if let Some((w, h)) = std::env::var("PINEPODS_WINDOW").ok().and_then(|v| {
        let (w, h) = v.split_once('x')?;
        Some((w.trim().parse::<f32>().ok()?, h.trim().parse::<f32>().ok()?))
    }) {
        return WindowBounds::centered(None, size(px(w), px(h)), cx);
    }
    let state = cx.try_global::<WindowState>().cloned().unwrap_or_default();
    let displays: Vec<Rect> = cx
        .displays()
        .iter()
        .map(|display| rect(display.bounds()))
        .collect();
    let min = Rect {
        x: 0.,
        y: 0.,
        width: MIN_SIZE.0,
        height: MIN_SIZE.1,
    };
    match state.bounds.and_then(|saved| fit(saved, &displays, min)) {
        Some(fitted) if state.maximized => WindowBounds::Maximized(bounds(fitted)),
        Some(fitted) => WindowBounds::Windowed(bounds(fitted)),
        None => WindowBounds::centered(None, size(px(DEFAULT_SIZE.0), px(DEFAULT_SIZE.1)), cx),
    }
}

/// `saved`, moved and shrunk to lie on the display it overlaps most, or `None` when
/// it's barely on any (a display was unplugged, say).
pub fn fit(saved: Rect, displays: &[Rect], min: Rect) -> Option<Rect> {
    let overlap = |d: &Rect| {
        let w = (saved.x + saved.width).min(d.x + d.width) - saved.x.max(d.x);
        let h = (saved.y + saved.height).min(d.y + d.height) - saved.y.max(d.y);
        (w.max(0.), h.max(0.))
    };
    let display = displays
        .iter()
        .filter(|d| {
            let (w, h) = overlap(d);
            w >= MIN_VISIBLE.0 && h >= MIN_VISIBLE.1
        })
        .max_by(|a, b| {
            let area = |d: &Rect| {
                let (w, h) = overlap(d);
                w * h
            };
            area(a).total_cmp(&area(b))
        })?;
    let width = saved.width.max(min.width).min(display.width);
    let height = saved.height.max(min.height).min(display.height);
    Some(Rect {
        x: saved.x.clamp(display.x, display.x + display.width - width),
        y: saved
            .y
            .clamp(display.y, display.y + display.height - height),
        width,
        height,
    })
}

fn rect(b: Bounds<Pixels>) -> Rect {
    Rect {
        x: f32::from(b.origin.x),
        y: f32::from(b.origin.y),
        width: f32::from(b.size.width),
        height: f32::from(b.size.height),
    }
}

fn bounds(r: Rect) -> Bounds<Pixels> {
    Bounds::new(point(px(r.x), px(r.y)), size(px(r.width), px(r.height)))
}

/// Saves where `window` is now.
pub fn save_bounds(window: &Window, cx: &mut App) {
    store(window.window_bounds(), cx);
}

fn store(window_bounds: WindowBounds, cx: &mut App) {
    let (saved, maximized) = match window_bounds {
        WindowBounds::Windowed(b) => (rect(b), false),
        WindowBounds::Maximized(b) => (rect(b), true),
        // Coming back full screen is rarely wanted; reopen at its windowed size.
        WindowBounds::Fullscreen(b) => (rect(b), false),
    };
    update(cx, |s| {
        s.bounds = Some(saved);
        s.maximized = maximized;
    });
}

/// Saves the window's place whenever it settles after a move or resize. Hold the
/// entity for as long as the window lives.
pub struct BoundsWatcher {
    _subscription: Subscription,
    save: Option<Task<()>>,
}

pub fn watch(window: &mut Window, cx: &mut App) -> Entity<BoundsWatcher> {
    cx.new(|cx: &mut Context<BoundsWatcher>| {
        let _subscription = cx.observe_window_bounds(window, |watcher, window, cx| {
            let now = window.window_bounds();
            watcher.save = Some(cx.spawn(async move |_, cx| {
                cx.background_executor().timer(SETTLE).await;
                cx.update(|cx| store(now, cx));
            }));
        });
        BoundsWatcher {
            _subscription,
            save: None,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{Rect, fit};

    fn r(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    const MIN: Rect = Rect {
        x: 0.,
        y: 0.,
        width: 900.,
        height: 600.,
    };

    #[test]
    fn a_window_on_screen_stays_put() {
        let displays = [r(0., 0., 1920., 1080.)];
        let saved = r(100., 80., 1200., 800.);
        assert_eq!(fit(saved, &displays, MIN), Some(saved));
    }

    #[test]
    fn a_window_on_a_missing_display_is_dropped() {
        let displays = [r(0., 0., 1920., 1080.)];
        assert_eq!(fit(r(2500., 100., 1200., 800.), &displays, MIN), None);
        // Only a sliver still showing.
        assert_eq!(fit(r(1850., 100., 1200., 800.), &displays, MIN), None);
    }

    #[test]
    fn a_window_hanging_off_the_edge_is_pulled_back() {
        let displays = [r(0., 0., 1440., 900.)];
        let fitted = fit(r(800., 500., 1200., 800.), &displays, MIN).unwrap();
        assert_eq!(fitted, r(240., 100., 1200., 800.));
    }

    #[test]
    fn a_window_bigger_than_its_display_shrinks() {
        let displays = [r(0., 0., 1280., 720.)];
        let fitted = fit(r(0., 0., 2560., 1440.), &displays, MIN).unwrap();
        assert_eq!(fitted, r(0., 0., 1280., 720.));
    }

    #[test]
    fn it_picks_the_display_it_was_mostly_on() {
        let displays = [r(0., 0., 1920., 1080.), r(1920., 0., 2560., 1440.)];
        let fitted = fit(r(1800., 100., 1200., 800.), &displays, MIN).unwrap();
        assert_eq!(fitted, r(1920., 100., 1200., 800.));
    }

    #[test]
    fn a_tiny_window_grows_to_the_minimum() {
        let displays = [r(0., 0., 1920., 1080.)];
        let fitted = fit(r(10., 10., 300., 200.), &displays, MIN).unwrap();
        assert_eq!(fitted, r(10., 10., 900., 600.));
    }
}
