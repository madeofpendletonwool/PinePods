//! Starting without the server: the saved session opens anyway, on the episodes
//! downloaded to this computer, with a banner to try the server again.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, WindowExt as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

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

/// Asks the server again; once it answers, the banner goes and Home opens.
fn try_again(window: &mut Window, cx: &mut App) {
    if cx.global::<Connection>().checking {
        return;
    }
    cx.global_mut::<Connection>().checking = true;
    cx.refresh_windows();
    let api = cx.global::<Session>().api();
    let forced = forced();
    let check = crate::runtime::spawn(async move {
        if forced {
            return false;
        }
        api.get_theme().await.is_ok()
    });
    window
        .spawn(cx, async move |cx| {
            let online = check.await.unwrap_or(false);
            cx.update(|window, cx| {
                set(!online, cx);
                if online {
                    // Send what was kept while offline.
                    cx.global::<Session>().services.outbox.retry();
                    window.push_notification(
                        Notification::success(t(cx, "downloads.back_online")),
                        cx,
                    );
                    crate::ui::root::load_theme(cx);
                    crate::ui::shell::go(crate::ui::shell::Route::Home, window, cx);
                } else {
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
