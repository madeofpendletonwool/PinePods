//! Without the server: a saved session opens anyway, on the episodes downloaded to
//! this computer, and a banner says so whenever the server is away, at the start or
//! later, until it's back.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, WindowExt as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::net::presence::Start;

use crate::i18n::{t, tn};
use crate::icons::Ph;
use crate::session::Session;

#[derive(Default)]
pub struct Connection {
    pub offline: bool,
    checking: bool,
}

impl Global for Connection {}

pub fn set(offline: bool, cx: &mut App) {
    cx.set_global(Connection {
        offline,
        checking: false,
    });
}

pub fn is_offline(cx: &App) -> bool {
    cx.try_global::<Connection>().is_some_and(|c| c.offline)
}

/// `PINEPODS_DEV_OFFLINE=1` starts as if the server were unreachable, for development
/// and screenshots.
pub fn forced() -> bool {
    std::env::var("PINEPODS_DEV_OFFLINE").is_ok_and(|v| v == "1")
}

/// What sign-in found out, for the services to start with.
pub fn start(cx: &App) -> Start {
    match (forced(), is_offline(cx)) {
        (true, _) => Start::Pretend,
        (false, true) => Start::Away,
        (false, false) => Start::Reached,
    }
}

/// Follows the session's server going away and coming back.
struct Follow(#[allow(dead_code)] Task<()>);

impl Global for Follow {}

pub fn follow(cx: &mut App) {
    let mut away = cx.global::<Session>().services.presence.subscribe();
    let task = cx.spawn(async move |cx| {
        while away.changed().await.is_ok() {
            let now = *away.borrow_and_update();
            cx.update(|cx| {
                // Trying again by hand may have said so already.
                if is_offline(cx) == now {
                    return;
                }
                set(now, cx);
                if !now {
                    crate::platform::with_main_window(cx, back_online);
                }
                cx.refresh_windows();
            });
        }
    });
    cx.set_global(Follow(task));
}

/// Signed out.
pub fn stop(cx: &mut App) {
    if cx.has_global::<Follow>() {
        cx.remove_global::<Follow>();
    }
    set(false, cx);
}

/// Says so, and fetches what the whole app shows.
fn back_online(window: &mut Window, cx: &mut App) {
    window.push_notification(Notification::success(t(cx, "downloads.back_online")), cx);
    crate::ui::root::load_theme(cx);
    crate::ui::labels::load(cx);
    if let Some(shell) = crate::ui::shell::current(cx) {
        shell.update(cx, |shell, cx| shell.count_inbox(cx)).ok();
    }
}

/// Asks the server again; once it answers, the banner goes and Home opens.
fn try_again(window: &mut Window, cx: &mut App) {
    if cx.global::<Connection>().checking {
        return;
    }
    cx.global_mut::<Connection>().checking = true;
    cx.refresh_windows();
    let presence = cx.global::<Session>().services.presence.clone();
    let check = crate::runtime::spawn(async move { presence.check().await });
    window
        .spawn(cx, async move |cx| {
            let online = check.await.unwrap_or(false);
            cx.update(|window, cx| {
                let was_offline = is_offline(cx);
                set(!online, cx);
                if online && was_offline {
                    back_online(window, cx);
                    crate::ui::shell::go(crate::ui::shell::Route::Home, window, cx);
                } else if !online {
                    window.push_notification(
                        Notification::warning(t(cx, "downloads.still_offline")),
                        cx,
                    );
                }
                cx.refresh_windows();
            })
            .ok();
        })
        .detach();
}

/// A strip above the page while offline.
pub fn banner(cx: &App) -> Option<AnyElement> {
    let connection = cx.try_global::<Connection>().filter(|c| c.offline)?;
    let theme = cx.theme();
    let waiting = cx
        .try_global::<Session>()
        .map_or(0, |s| s.services.outbox.len());
    Some(
        h_flex()
            .w_full()
            .gap_3()
            .px_8()
            .py_2()
            .bg(theme.warning.opacity(0.15))
            .text_sm()
            .child(Icon::new(Ph::WifiSlash).small().text_color(theme.warning))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(t(cx, "downloads.offline_banner")),
            )
            .when(waiting > 0, |banner| {
                banner.child(
                    div()
                        .flex_shrink_0()
                        .text_color(theme.muted_foreground)
                        .child(tn(cx, "downloads.waiting_changes", waiting as i64)),
                )
            })
            .child(
                Button::new("offline-retry")
                    .icon(Ph::ArrowClockwise)
                    .label(t(cx, "downloads.offline_retry"))
                    .ghost()
                    .small()
                    .loading(connection.checking)
                    .on_click(|_, window, cx| try_again(window, cx)),
            )
            .into_any_element(),
    )
}
