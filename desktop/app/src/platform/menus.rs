//! The menu bar and the dock menu. Shortcuts shown in them come from the key
//! bindings in `shell::bind_keys`.

use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::*;

use super::*;
use crate::i18n::t;

pub fn set_menus(cx: &mut App) {
    let now = cx.global::<NowPlaying>().clone();
    let item = |key: &str, action: &dyn Action, cx: &App| MenuItem::Action {
        name: t(cx, key),
        action: action.boxed_clone(),
        os_action: None,
        checked: false,
        disabled: false,
    };

    let mut app_items = vec![
        item("menu.about", &About, cx),
        item("menu.check_updates", &CheckForUpdates, cx),
        MenuItem::separator(),
        item("menu.settings", &OpenSettings, cx),
        item("menu.sign_out", &SignOut, cx).disabled(!cx.has_global::<Session>()),
        MenuItem::separator(),
    ];
    if cfg!(target_os = "macos") {
        app_items.extend([
            MenuItem::os_submenu(t(cx, "menu.services"), SystemMenuType::Services),
            MenuItem::separator(),
            item("menu.hide", &HideApp, cx),
            item("menu.hide_others", &HideOthers, cx),
            item("menu.show_all", &ShowAll, cx),
            MenuItem::separator(),
        ]);
    }
    app_items.push(item("menu.quit", &Quit, cx));

    let edit = vec![
        MenuItem::os_action(t(cx, "menu.undo"), Undo, OsAction::Undo),
        MenuItem::os_action(t(cx, "menu.redo"), Redo, OsAction::Redo),
        MenuItem::separator(),
        MenuItem::os_action(t(cx, "menu.cut"), Cut, OsAction::Cut),
        MenuItem::os_action(t(cx, "menu.copy"), Copy, OsAction::Copy),
        MenuItem::os_action(t(cx, "menu.paste"), Paste, OsAction::Paste),
        MenuItem::os_action(t(cx, "menu.select_all"), SelectAll, OsAction::SelectAll),
    ];

    let mut view = vec![
        item("menu.toggle_sidebar", &ToggleSidebar, cx),
        item("menu.now_playing", &ToggleNowPlaying, cx),
        MenuItem::separator(),
        item("menu.back", &GoBack, cx),
        MenuItem::separator(),
    ];
    view.extend(
        shell::nav_pages()
            .into_iter()
            .enumerate()
            .map(|(i, (_, key))| item(key, &GoToPage(i), cx)),
    );
    view.push(item("nav.settings", &OpenSettings, cx));

    let toggle = if now.playing {
        "menu.pause"
    } else {
        "menu.play"
    };
    let playback = vec![
        item(toggle, &TogglePlay, cx),
        item("menu.skip_back", &SkipBack, cx),
        item("menu.skip_forward", &SkipForward, cx),
        MenuItem::separator(),
        item("menu.speed_up", &SpeedUp, cx),
        item("menu.speed_down", &SpeedDown, cx),
        MenuItem::separator(),
        item("menu.volume_up", &VolumeUp, cx),
        item("menu.volume_down", &VolumeDown, cx),
    ];

    let window = vec![
        item("menu.minimize", &Minimize, cx),
        item("menu.zoom", &Zoom, cx),
        item("menu.close_window", &CloseWindow, cx),
        MenuItem::separator(),
        item("mini.title", &OpenMiniPlayer, cx),
        item("menu.show_window", &ShowWindow, cx),
    ];

    let help = vec![
        item("menu.website", &OpenWebsite, cx),
        item("menu.docs", &OpenDocs, cx),
        item("menu.report_issue", &ReportIssue, cx),
    ];

    cx.set_menus([
        // macOS names the first menu after the app whatever it's called here.
        Menu::new("PinePods").items(app_items),
        Menu::new(t(cx, "menu.edit")).items(edit),
        Menu::new(t(cx, "menu.view")).items(view),
        Menu::new(t(cx, "menu.playback")).items(playback),
        Menu::new(t(cx, "menu.window")).items(window),
        Menu::new(t(cx, "menu.help")).items(help),
    ]);
}

/// The dock icon's menu on macOS: what's playing and the transport.
pub fn set_dock_menu(now: &NowPlaying, cx: &mut App) {
    if !cfg!(target_os = "macos") {
        return;
    }
    let mut items = Vec::new();
    let playing = now.title.is_some();
    if let Some(title) = &now.title {
        items.push(MenuItem::action(shorten(title, 48), ShowWindow));
        items.push(MenuItem::separator());
    }
    let toggle = if now.playing {
        "menu.pause"
    } else {
        "menu.play"
    };
    items.extend([
        MenuItem::action(t(cx, toggle), TogglePlay).disabled(!playing),
        MenuItem::action(t(cx, "menu.skip_back"), SkipBack).disabled(!playing),
        MenuItem::action(t(cx, "menu.skip_forward"), SkipForward).disabled(!playing),
    ]);
    cx.set_dock_menu(items);
}
