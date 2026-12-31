//! The tray icon (the menu bar on macOS): what's playing, play/pause, skips, show the
//! window and quit.
//!
//! `tray-icon` hooks into the event loop GPUI already runs on macOS and Windows; on
//! Linux it uses StatusNotifierItem over D-Bus on a thread of its own, so no GTK.
//! Its events arrive on whichever thread it likes and are handed to the UI thread.

use futures::StreamExt as _;
use futures::channel::mpsc::unbounded;
use gpui_kit::*;
use tray_icon::menu::{IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use super::NowPlaying;
use crate::i18n::t;
use crate::ui::actions;

/// The tray icon, while there is one.
pub struct Tray(TrayIcon);

impl Global for Tray {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Command {
    TogglePlay,
    SkipBack,
    SkipForward,
    Mini,
    Show,
    Quit,
}

impl Command {
    const ALL: [Command; 6] = [
        Command::TogglePlay,
        Command::SkipBack,
        Command::SkipForward,
        Command::Mini,
        Command::Show,
        Command::Quit,
    ];

    fn id(self) -> &'static str {
        match self {
            Command::TogglePlay => "toggle-play",
            Command::SkipBack => "skip-back",
            Command::SkipForward => "skip-forward",
            Command::Mini => "mini",
            Command::Show => "show",
            Command::Quit => "quit",
        }
    }

    fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.id() == id)
    }

    fn run(self, cx: &mut App) {
        match self {
            Command::TogglePlay => actions::toggle_play(cx),
            Command::SkipBack => actions::skip_back(cx),
            Command::SkipForward => actions::skip_forward(cx),
            Command::Mini => super::mini::open(cx),
            Command::Show => super::show_window(cx),
            Command::Quit => cx.quit(),
        }
    }
}

/// Puts the icon in the tray. Returns whether it worked: Linux desktops without a
/// StatusNotifier host (GNOME without the AppIndicator extension) have no tray.
pub fn start(now: &NowPlaying, cx: &mut App) -> bool {
    let (tx, mut rx) = unbounded::<Command>();
    let menu_tx = tx.clone();
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        if let Some(command) = Command::from_id(event.id.as_ref()) {
            let _ = menu_tx.unbounded_send(command);
        }
    }));
    // macOS opens the menu on any click. Elsewhere a left click shows the window
    // and the menu is on the right button.
    #[cfg(not(target_os = "macos"))]
    tray_icon::TrayIconEvent::set_event_handler(Some(move |event| {
        use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            let _ = tx.unbounded_send(Command::Show);
        }
    }));
    #[cfg(target_os = "macos")]
    drop(tx);

    let Some(icon) = icon() else {
        return false;
    };
    let built = TrayIconBuilder::new()
        .with_id("pinepods")
        .with_icon(icon)
        .with_icon_as_template(cfg!(target_os = "macos"))
        .with_menu_on_left_click(cfg!(target_os = "macos"))
        .with_tooltip(tooltip(now))
        .with_menu(Box::new(menu(now, cx)))
        .build();
    let tray = match built {
        Ok(tray) => tray,
        Err(e) => {
            tracing::warn!("no tray icon: {e}");
            return false;
        }
    };
    cx.set_global(Tray(tray));
    cx.spawn(async move |cx| {
        while let Some(command) = rx.next().await {
            cx.update(|cx| command.run(cx));
        }
    })
    .detach();
    true
}

/// Shows `now` in the tray's menu and tooltip.
pub fn update(now: &NowPlaying, cx: &mut App) {
    let menu = menu(now, cx);
    let Some(tray) = cx.try_global::<Tray>() else {
        return;
    };
    // Rebuilt rather than edited: the Linux backend only sends a menu when it's set.
    tray.0.set_menu(Some(Box::new(menu)));
    if let Err(e) = tray.0.set_tooltip(Some(tooltip(now))) {
        tracing::debug!("couldn't set the tray tooltip: {e}");
    }
}

fn tooltip(now: &NowPlaying) -> String {
    match &now.title {
        Some(title) if now.podcast.is_empty() => title.clone(),
        Some(title) => format!("{title} — {}", now.podcast),
        None => "PinePods".into(),
    }
}

fn menu(now: &NowPlaying, cx: &App) -> Menu {
    let item = |command: Command, key: &str, enabled: bool| {
        MenuItem::with_id(command.id(), t(cx, key), enabled, None)
    };
    let playing = now.title.is_some();
    let mut items: Vec<Box<dyn IsMenuItem>> = Vec::new();
    if let Some(title) = &now.title {
        items.push(Box::new(MenuItem::new(
            super::shorten(title, 48),
            false,
            None,
        )));
        if !now.podcast.is_empty() {
            items.push(Box::new(MenuItem::new(
                super::shorten(&now.podcast, 48),
                false,
                None,
            )));
        }
        items.push(Box::new(PredefinedMenuItem::separator()));
    } else {
        items.push(Box::new(MenuItem::new(
            t(cx, "tray.nothing_playing"),
            false,
            None,
        )));
        items.push(Box::new(PredefinedMenuItem::separator()));
    }
    let toggle = if now.playing {
        "tray.pause"
    } else {
        "tray.play"
    };
    items.push(Box::new(item(Command::TogglePlay, toggle, playing)));
    items.push(Box::new(item(Command::SkipBack, "tray.skip_back", playing)));
    items.push(Box::new(item(
        Command::SkipForward,
        "tray.skip_forward",
        playing,
    )));
    items.push(Box::new(PredefinedMenuItem::separator()));
    items.push(Box::new(item(Command::Mini, "mini.title", true)));
    items.push(Box::new(item(Command::Show, "tray.show", true)));
    items.push(Box::new(item(Command::Quit, "tray.quit", true)));
    let menu = Menu::new();
    for item in &items {
        if let Err(e) = menu.append(item.as_ref()) {
            tracing::debug!("couldn't add a tray menu item: {e}");
        }
    }
    menu
}

/// A black template the system tints on macOS; the full-colour logo elsewhere.
fn icon() -> Option<Icon> {
    let path = if cfg!(target_os = "macos") {
        "images/tray-template.png"
    } else {
        "images/logo.png"
    };
    let bytes = crate::assets::load(path)?;
    let image = match image::load_from_memory(&bytes) {
        Ok(image) => image,
        Err(e) => {
            tracing::warn!("no tray icon: couldn't read {path}: {e}");
            return None;
        }
    };
    // Trays draw at 16 to 32 pixels; anything bigger is just more to scale down.
    let image = if image.width() > 64 {
        image.resize(64, 64, image::imageops::FilterType::Lanczos3)
    } else {
        image
    };
    let rgba = image.into_rgba8();
    let (width, height) = rgba.dimensions();
    Icon::from_rgba(rgba.into_raw(), width, height)
        .inspect_err(|e| tracing::warn!("no tray icon: {e}"))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::Command;

    #[test]
    fn menu_ids_round_trip() {
        for command in Command::ALL {
            assert_eq!(Command::from_id(command.id()), Some(command));
        }
        assert_eq!(Command::from_id("nope"), None);
    }
}
