//! Where the app meets the desktop: the menu bar, the tray icon and dock menu, the
//! window coming and going (playback carries on without it), its saved place, the
//! About window and keeping to one running copy.

pub mod about;
pub mod autostart;
pub mod background;
pub mod deep_link;
mod menus;
pub mod mini;
pub mod single_instance;
mod tray;
pub mod updates;
pub mod window_state;

use futures::StreamExt as _;
use gpui_kit::component::TitleBar;
use gpui_kit::*;
use pinepods_core::playback::{PlaybackState, PlayerState};

use crate::i18n::{I18n, t};
use crate::session::Session;
use crate::settings::Settings;
use crate::ui::actions::{
    self, FocusSearch, GoBack, Quit, SkipBack, SkipForward, ToggleNowPlaying, TogglePlay,
    VolumeDown, VolumeUp,
};
use crate::ui::root::RootView;
use crate::ui::shell::{self, Route, Shell};

pub const APP_ID: &str = "com.gooseberrydevelopment.pinepods.desktop";
const WEBSITE: &str = "https://www.pinepods.online";
const DOCS: &str = "https://www.pinepods.online/docs/intro";
const ISSUES: &str = "https://github.com/madeofpendletonwool/PinePods/issues";
const SOURCE: &str = "https://github.com/madeofpendletonwool/PinePods";

gpui_kit::actions!(
    app,
    [
        About,
        CheckForUpdates,
        OpenSettings,
        SignOut,
        HideApp,
        HideOthers,
        ShowAll,
        ShowWindow,
        Minimize,
        Zoom,
        CloseWindow,
        ToggleSidebar,
        OpenMiniPlayer,
        OpenWebsite,
        OpenDocs,
        ReportIssue,
    ]
);
gpui_kit::actions!(player, [SpeedUp, SpeedDown]);

/// Opens the sidebar's nth page, counting from zero.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = app, no_json)]
pub struct GoToPage(pub usize);

/// The window, while it's open.
struct MainWindow {
    handle: AnyWindowHandle,
    _bounds: Entity<window_state::BoundsWatcher>,
}

impl Global for MainWindow {}

/// What's playing, as the tray, dock and menus show it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NowPlaying {
    pub title: Option<String>,
    pub podcast: String,
    pub playing: bool,
}

impl Global for NowPlaying {}

impl NowPlaying {
    fn of(state: &PlayerState) -> Self {
        let Some(episode) = &state.current_episode else {
            return Self::default();
        };
        Self {
            title: Some(episode.episode_title.clone()),
            podcast: episode.podcast_name.clone().unwrap_or_default(),
            playing: matches!(
                state.playback_state,
                PlaybackState::Playing | PlaybackState::Loading
            ),
        }
    }
}

/// Watches the signed-in account's player for the tray and menus.
struct PlaybackWatch(#[allow(dead_code)] Task<()>);

impl Global for PlaybackWatch {}

/// Sets up the menus, tray, dock menu and the handlers for every app-wide command,
/// then opens the window. `launches` brings later launches and the links the system
/// opens to this copy.
pub fn init(
    launches: impl futures::Stream<Item = single_instance::Launch> + Unpin + 'static,
    cx: &mut App,
) {
    cx.set_global(window_state::WindowState::load());
    cx.set_global(NowPlaying::default());
    cx.set_global(deep_link::SignInLink::default());
    // Closing the window doesn't quit: `on_window_closed` decides.
    cx.set_quit_mode(QuitMode::Explicit);
    register_actions(cx);
    background::listen(cx);
    updates::init(cx);
    menus::set_menus(cx);
    cx.observe_global::<I18n>(refresh).detach();
    if tray::start(&NowPlaying::default(), cx) {
        tracing::debug!("tray icon added");
    }
    cx.on_window_closed(|cx, id| {
        let was_main = cx
            .try_global::<MainWindow>()
            .is_some_and(|main| main.handle.window_id() == id);
        if was_main && !keeps_running(cx) {
            cx.quit();
        } else if was_main {
            tell_about_tray(cx);
        }
    })
    .detach();
    cx.on_app_quit(|cx| {
        if let Some(window) = main_window(cx) {
            window
                .update(cx, |_, window, cx| window_state::save_bounds(window, cx))
                .ok();
        }
        if let Some(session) = cx.try_global::<Session>() {
            // Waited for here: the app is gone moments after this returns. Each part
            // gives up by itself when the server doesn't answer.
            let services = session.services.clone();
            crate::runtime::RUNTIME.block_on(async move { services.shutdown().await });
        }
        async {}
    })
    .detach();
    quit_when_asked(cx);
    let mut launches = launches;
    cx.spawn(async move |cx| {
        while let Some(launch) = launches.next().await {
            cx.update(|cx| match launch {
                Some(link) => deep_link::open(&link, cx),
                None => show_window(cx),
            });
        }
    })
    .detach();
    // Started by the system at sign-in: stay in the tray, where there is one.
    open_main_window(!(autostart::starts_hidden() && keeps_running(cx)), cx);
    if std::env::var_os("PINEPODS_DEV_MINI").is_some() {
        cx.spawn(async move |cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(3))
                .await;
            cx.update(mini::open);
        })
        .detach();
    }
}

/// Logging out or shutting down ends the app with a signal, which would otherwise
/// skip saving where playback was.
#[cfg(unix)]
fn quit_when_asked(cx: &mut App) {
    let signal = {
        let _guard = crate::runtime::RUNTIME.enter();
        end_signal()
    };
    match signal {
        Ok(signal) => cx
            .spawn(async move |cx| {
                signal.await;
                tracing::info!("asked to end; quitting");
                cx.update(|cx| cx.quit());
            })
            .detach(),
        Err(e) => tracing::warn!("couldn't listen for the end of the session: {e}"),
    }
}

#[cfg(not(unix))]
fn quit_when_asked(_: &mut App) {}

/// Resolves when the system (or Ctrl-C) asks this process to end.
#[cfg(unix)]
fn end_signal() -> std::io::Result<impl Future<Output = ()> + Send> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    Ok(async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
    })
}

/// Whether the app stays running once its window closes: only when asked to, and
/// only where it can be found again, through the dock or the tray.
fn keeps_running(cx: &App) -> bool {
    cx.global::<Settings>().keep_playing_on_close
        && (cfg!(target_os = "macos") || cx.has_global::<tray::Tray>())
}

/// The first time the window closes, says where the app went.
fn tell_about_tray(cx: &mut App) {
    if cx.global::<Settings>().told_about_tray {
        return;
    }
    Settings::update(cx, |s| s.told_about_tray = true);
    cx.show_system_notification(SystemNotification {
        tag: "tray".into(),
        title: t(cx, "desktop.still_running"),
        body: t(cx, "settings.keep_playing_description"),
        actions: Vec::new(),
    });
}

/// The dock icon was clicked (macOS) with no window showing.
pub fn on_reopen(cx: &mut App) {
    show_window(cx);
}

/// Opens the window; one that isn't shown still signs in and plays.
fn open_main_window(show: bool, cx: &mut App) {
    let mut options = TitleBar::window_options();
    options.window_bounds = Some(window_state::restore(cx));
    let (min_width, min_height) = window_state::MIN_SIZE;
    options.window_min_size = Some(size(px(min_width), px(min_height)));
    options.app_id = Some(APP_ID.into());
    options.show = show;
    options.focus = show;
    let opened = gpui_kit::open_window(options, cx, |window, cx| {
        window.set_window_title("PinePods");
        window.on_window_should_close(cx, |window, cx| {
            window_state::save_bounds(window, cx);
            true
        });
        let watcher = window_state::watch(window, cx);
        cx.set_global(MainWindow {
            handle: window.window_handle(),
            _bounds: watcher,
        });
        cx.new(|cx| RootView::new(window, cx))
    });
    if let Err(e) = opened {
        tracing::error!("couldn't open the window: {e:#}");
        cx.quit();
        return;
    }
    // `PINEPODS_DEV_BACKGROUND` opens behind other windows, for screenshots.
    if show && std::env::var_os("PINEPODS_DEV_BACKGROUND").is_none() {
        cx.activate(true);
    }
}

fn main_window(cx: &App) -> Option<AnyWindowHandle> {
    let handle = cx.try_global::<MainWindow>()?.handle;
    cx.windows().contains(&handle).then_some(handle)
}

/// Brings the window forward, opening it again if it was closed.
///
/// Like the helpers below, this waits for the current update to finish: a command
/// from the menu can arrive while the window is busy handling it, and a window
/// can't be updated from inside its own update.
pub fn show_window(cx: &mut App) {
    cx.defer(|cx| {
        match main_window(cx) {
            Some(window) => {
                window
                    .update(cx, |_, window, _| window.activate_window())
                    .ok();
            }
            None => open_main_window(true, cx),
        }
        cx.activate(true);
    });
}

pub fn with_main_window(cx: &mut App, f: impl FnOnce(&mut Window, &mut App) + 'static) {
    cx.defer(move |cx| {
        if let Some(window) = main_window(cx) {
            window.update(cx, |_, window, cx| f(window, cx)).ok();
        }
    });
}

fn with_shell(
    cx: &mut App,
    f: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>) + 'static,
) {
    with_main_window(cx, move |window, cx| {
        if let Some(shell) = shell::current(cx) {
            shell.update(cx, |shell, cx| f(shell, window, cx)).ok();
        }
    });
}

/// Shows the window on `route`.
fn open(route: Route, cx: &mut App) {
    show_window(cx);
    with_main_window(cx, |window, cx| shell::go(route, window, cx));
}

/// Handlers for commands from the menu bar, dock menu and shortcuts. They run when
/// the window doesn't handle a command itself, or when there's no window at all.
fn register_actions(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &TogglePlay, cx| actions::toggle_play(cx));
    cx.on_action(|_: &SkipForward, cx| actions::skip_forward(cx));
    cx.on_action(|_: &SkipBack, cx| actions::skip_back(cx));
    cx.on_action(|_: &VolumeUp, cx| step_volume(VOLUME_STEP, cx));
    cx.on_action(|_: &VolumeDown, cx| step_volume(-VOLUME_STEP, cx));
    cx.on_action(|_: &SpeedUp, cx| step_speed(true, cx));
    cx.on_action(|_: &SpeedDown, cx| step_speed(false, cx));
    cx.on_action(|_: &About, cx| about::open(cx));
    cx.on_action(|_: &CheckForUpdates, cx| updates::check(true, cx));
    cx.on_action(|_: &OpenSettings, cx| open(Route::Settings, cx));
    cx.on_action(|_: &FocusSearch, cx| open(Route::Search, cx));
    cx.on_action(|page: &GoToPage, cx| {
        if let Some((route, _)) = shell::nav_pages().into_iter().nth(page.0) {
            open(route, cx);
        }
    });
    cx.on_action(|_: &GoBack, cx| {
        with_shell(cx, |shell, window, cx| shell.go_back(&GoBack, window, cx))
    });
    cx.on_action(|_: &ToggleNowPlaying, cx| {
        show_window(cx);
        with_shell(cx, |shell, window, cx| {
            shell.toggle_now_playing(&ToggleNowPlaying, window, cx)
        });
    });
    cx.on_action(|_: &SignOut, cx| {
        show_window(cx);
        with_shell(cx, |shell, window, cx| shell.sign_out(window, cx));
    });
    cx.on_action(|_: &ToggleSidebar, cx| {
        Settings::update(cx, |s| s.sidebar_collapsed = !s.sidebar_collapsed);
        cx.refresh_windows();
    });
    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &ShowWindow, cx| show_window(cx));
    cx.on_action(|_: &OpenMiniPlayer, cx| mini::open(cx));
    cx.on_action(|_: &Minimize, cx| with_main_window(cx, |window, _| window.minimize_window()));
    cx.on_action(|_: &Zoom, cx| with_main_window(cx, |window, _| window.zoom_window()));
    cx.on_action(|_: &CloseWindow, cx| {
        let Some(window) = cx.active_window().or_else(|| main_window(cx)) else {
            return;
        };
        cx.defer(move |cx| {
            window
                .update(cx, |_, window, cx| {
                    window_state::save_bounds(window, cx);
                    window.remove_window();
                })
                .ok();
        });
    });
    cx.on_action(|_: &OpenWebsite, cx| cx.open_url(WEBSITE));
    cx.on_action(|_: &OpenDocs, cx| cx.open_url(DOCS));
    cx.on_action(|_: &ReportIssue, cx| cx.open_url(ISSUES));
}

const VOLUME_STEP: f32 = 0.1;

fn step_volume(by: f32, cx: &mut App) {
    let Some(session) = cx.try_global::<Session>() else {
        return;
    };
    let now = session.playback().subscribe().borrow().volume;
    // Stay on the step's grid, so ten presses always reach silence.
    let volume = ((now + by) / VOLUME_STEP).round() * VOLUME_STEP;
    actions::set_volume(volume, cx);
}

fn step_speed(up: bool, cx: &mut App) {
    let Some(session) = cx.try_global::<Session>() else {
        return;
    };
    let now = session.playback().subscribe().borrow().speed;
    if let Some(speed) = next_speed(now, up) {
        actions::set_speed(speed, cx);
    }
}

/// The next speed the player bar offers above or below `now`.
fn next_speed(now: f32, up: bool) -> Option<f32> {
    let speeds = crate::ui::controls::SPEEDS.iter().copied();
    if up {
        speeds.into_iter().find(|&s| s > now + 0.01)
    } else {
        speeds.rev().find(|&s| s < now - 0.01)
    }
}

/// The account's player started: follow it in the tray, dock and menus.
pub fn session_started(cx: &mut App) {
    let Some(session) = cx.try_global::<Session>() else {
        return;
    };
    let mut updates = session.playback().subscribe();
    let task = cx.spawn(async move |cx| {
        loop {
            let now = NowPlaying::of(&updates.borrow_and_update());
            cx.update(|cx| show(now, cx));
            if updates.changed().await.is_err() {
                break;
            }
        }
        cx.update(|cx| show(NowPlaying::default(), cx));
    });
    cx.set_global(PlaybackWatch(task));
    background::start(cx);
}

/// Signed out: nothing is playing any more.
pub fn session_ended(cx: &mut App) {
    background::stop(cx);
    mini::close(cx);
    if cx.has_global::<PlaybackWatch>() {
        cx.remove_global::<PlaybackWatch>();
    }
    show(NowPlaying::default(), cx);
}

/// Shows `now` wherever it appears, if it changed. Position ticks don't count.
fn show(now: NowPlaying, cx: &mut App) {
    if cx.try_global::<NowPlaying>() == Some(&now) {
        return;
    }
    cx.set_global(now);
    refresh(cx);
}

/// Redraws the menus, dock menu and tray, for a new language or a new episode.
fn refresh(cx: &mut App) {
    let now = cx.global::<NowPlaying>().clone();
    menus::set_menus(cx);
    menus::set_dock_menu(&now, cx);
    tray::update(&now, cx);
}

/// `text` cut to `max` characters with an ellipsis, for menus.
fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

#[cfg(test)]
mod tests {
    use super::{next_speed, shorten};

    #[cfg(unix)]
    #[tokio::test]
    async fn a_request_to_end_is_noticed() {
        let signal = super::end_signal().unwrap();
        let pid = std::process::id().to_string();
        let sent = std::process::Command::new("kill")
            .args(["-TERM", &pid])
            .status();
        assert!(sent.unwrap().success());
        tokio::time::timeout(std::time::Duration::from_secs(5), signal)
            .await
            .unwrap();
    }

    #[test]
    fn speeds_step_through_the_player_bar_choices() {
        assert_eq!(next_speed(1.0, true), Some(1.1));
        assert_eq!(next_speed(1.0, false), Some(0.75));
        assert_eq!(next_speed(1.3, true), Some(1.5));
        assert_eq!(next_speed(3.0, true), None);
        assert_eq!(next_speed(0.75, false), None);
    }

    #[test]
    fn long_titles_are_shortened() {
        assert_eq!(shorten("Pilot", 10), "Pilot");
        assert_eq!(shorten("A very long episode title", 10), "A very lo…");
    }
}
