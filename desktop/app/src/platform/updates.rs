//! New versions: a check at startup and from the menu, a strip above the page
//! when one is out, then download, verify and install (`pinepods_core::update`).
//!
//! Development builds don't check unless `PINEPODS_UPDATE_MANIFEST` names a
//! manifest to try.
//! `PINEPODS_DEV_UPDATE_INSTALL=1` installs what it finds without a click.

use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex,
};
use gpui_kit::*;
use pinepods_core::update::{self, Kind, Update};

use crate::i18n::{t, tf};
use crate::icons::Ph;
use crate::runtime;
use crate::settings::Settings;

const FIRST_CHECK: Duration = Duration::from_secs(8);
/// The app can stay open in the tray for days.
const RECHECK: Duration = Duration::from_secs(12 * 60 * 60);

#[derive(Default)]
enum Status {
    #[default]
    Idle,
    Checking,
    Available(Update),
    Downloading {
        update: Update,
        percent: Option<u8>,
    },
    Installing(Update),
}

#[derive(Default)]
pub struct Updates {
    status: Status,
    /// A version "Later" was clicked for: automatic checks don't offer it again.
    dismissed: Option<String>,
    _task: Option<Task<()>>,
}

impl Global for Updates {}

/// Installs without asking, to try the whole path where clicks can't be scripted.
fn auto_install() -> bool {
    std::env::var("PINEPODS_DEV_UPDATE_INSTALL").is_ok_and(|v| v == "1")
}

/// Whether this build updates itself at all.
pub fn supported() -> bool {
    Kind::current().is_some()
        && (!cfg!(debug_assertions) || std::env::var_os("PINEPODS_UPDATE_MANIFEST").is_some())
}

pub fn init(cx: &mut App) {
    cx.set_global(Updates::default());
    if !supported() {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(FIRST_CHECK).await;
        loop {
            cx.update(|cx| {
                if cx.global::<Settings>().check_for_updates {
                    check(false, cx);
                }
            });
            cx.background_executor().timer(RECHECK).await;
        }
    })
    .detach();
}

/// Looks for a new version. `manual` (from the menu) reports the outcome either
/// way and offers a version that was put off.
pub fn check(manual: bool, cx: &mut App) {
    if !supported() {
        if manual {
            notify(Notification::info(t(cx, "update.dev_build")), cx);
        }
        return;
    }
    match &cx.global::<Updates>().status {
        Status::Idle => {}
        // Already showing one: the menu brings the window forward to it.
        Status::Available(_) | Status::Downloading { .. } | Status::Installing(_) => {
            if manual {
                super::show_window(cx);
            }
            return;
        }
        Status::Checking => return,
    }
    cx.global_mut::<Updates>().status = Status::Checking;
    let request = runtime::spawn(update::check(env!("CARGO_PKG_VERSION")));
    let task = cx.spawn(async move |cx| {
        let result = request
            .await
            .unwrap_or_else(|e| Err(update::UpdateError::Install(e.to_string())));
        cx.update(|cx| {
            let updates = cx.global_mut::<Updates>();
            updates.status = Status::Idle;
            match result {
                Ok(Some(found)) => {
                    if manual || updates.dismissed.as_deref() != Some(&found.version) {
                        tracing::info!("PinePods {} is available", found.version);
                        let installs = found.kind.installs();
                        updates.status = Status::Available(found);
                        if installs && auto_install() {
                            install(cx);
                        }
                    }
                    if manual {
                        super::show_window(cx);
                    }
                }
                Ok(None) => {
                    if manual {
                        notify(Notification::success(t(cx, "update.up_to_date")), cx);
                    }
                }
                Err(e) => {
                    tracing::warn!("update check failed: {e}");
                    if manual {
                        let message = tf(cx, "update.check_failed", &[("error", &e)]);
                        notify(Notification::error(message), cx);
                    }
                }
            }
            cx.refresh_windows();
        });
    });
    cx.global_mut::<Updates>()._task = Some(task);
}

/// Downloads the offered version, checks its signature and installs it. Kinds that
/// restart quit the app once it's in place.
fn install(cx: &mut App) {
    let updates = cx.global_mut::<Updates>();
    let Status::Available(found) = std::mem::take(&mut updates.status) else {
        return;
    };
    updates.status = Status::Downloading {
        update: found.clone(),
        percent: None,
    };
    let (tx, mut rx) = tokio::sync::watch::channel(None::<u8>);
    let download = {
        let found = found.clone();
        runtime::spawn(async move {
            let file = update::download(&found, |got, total| {
                let percent = total
                    .filter(|&t| t > 0)
                    .map(|t| (got * 100 / t).min(100) as u8);
                tx.send_if_modified(|now| std::mem::replace(now, percent) != percent);
            })
            .await?;
            let kind = found.kind;
            tokio::task::spawn_blocking(move || update::install(kind, &file))
                .await
                .map_err(|e| update::UpdateError::Install(e.to_string()))?
        })
    };
    let progress = cx.spawn(async move |cx| {
        while rx.changed().await.is_ok() {
            let percent = *rx.borrow_and_update();
            cx.update(|cx| {
                if let Status::Downloading { percent: now, .. } =
                    &mut cx.global_mut::<Updates>().status
                {
                    *now = percent;
                }
                cx.refresh_windows();
            });
        }
    });
    cx.global_mut::<Updates>()._task = Some(cx.spawn(async move |cx| {
        let result = download
            .await
            .unwrap_or_else(|e| Err(update::UpdateError::Install(e.to_string())));
        drop(progress);
        cx.update(|cx| {
            match result {
                Ok(()) if found.kind.restarts() => {
                    tracing::info!("installed PinePods {}; restarting", found.version);
                    cx.global_mut::<Updates>().status = Status::Installing(found);
                    cx.refresh_windows();
                    cx.quit();
                    return;
                }
                Ok(()) => {
                    notify(Notification::info(t(cx, "update.installer_opened")), cx);
                    cx.global_mut::<Updates>().status = Status::Idle;
                }
                Err(e) => {
                    tracing::warn!("update failed: {e}");
                    let message = tf(cx, "update.failed", &[("error", &e)]);
                    notify(Notification::error(message), cx);
                    // Offer it again; the next try downloads afresh.
                    cx.global_mut::<Updates>().status = Status::Available(found);
                }
            }
            cx.refresh_windows();
        });
    }));
    cx.refresh_windows();
}

fn dismiss(cx: &mut App) {
    let updates = cx.global_mut::<Updates>();
    if let Status::Available(found) = std::mem::take(&mut updates.status) {
        updates.dismissed = Some(found.version);
    }
    cx.refresh_windows();
}

fn notify(notification: Notification, cx: &mut App) {
    super::with_main_window(cx, move |window, cx| {
        window.push_notification(notification, cx)
    });
}

/// A strip above the page while a new version is offered or on its way.
pub fn banner(cx: &App) -> Option<AnyElement> {
    let status = &cx.try_global::<Updates>()?.status;
    let theme = cx.theme();
    let (text, busy, found) = match status {
        Status::Available(found) => (
            tf(
                cx,
                if found.kind.installs() {
                    "update.available"
                } else {
                    "update.available_elsewhere"
                },
                &[("version", &found.version)],
            ),
            false,
            found,
        ),
        Status::Downloading { update, percent } => (
            tf(
                cx,
                "update.downloading",
                &[
                    ("version", &update.version),
                    ("percent", &percent.unwrap_or(0)),
                ],
            ),
            true,
            update,
        ),
        Status::Installing(found) => (
            tf(cx, "update.installing", &[("version", &found.version)]),
            true,
            found,
        ),
        Status::Idle | Status::Checking => return None,
    };
    let action = if found.kind.restarts() {
        "update.install"
    } else {
        "update.download"
    };
    let installs = found.kind.installs();
    let notes = found.notes.clone().filter(|n| n.starts_with("https://"));
    Some(
        h_flex()
            .w_full()
            .gap_3()
            .px_8()
            .py_2()
            .bg(crate::theme::accent(cx).opacity(0.12))
            .text_sm()
            .child(
                Icon::new(Ph::DownloadSimple)
                    .small()
                    .text_color(crate::theme::accent(cx)),
            )
            .child(div().flex_1().min_w_0().truncate().child(text))
            .children(notes.filter(|_| !busy).map(|url| {
                Button::new("update-notes")
                    .label(t(cx, "update.notes"))
                    .ghost()
                    .small()
                    .on_click(move |_, _, cx| cx.open_url(&url))
            }))
            .children((!busy).then(|| {
                Button::new("update-later")
                    .label(t(cx, "update.later"))
                    .ghost()
                    .small()
                    .on_click(|_, _, cx| dismiss(cx))
            }))
            .children(installs.then(|| {
                Button::new("update-install")
                    .icon(Ph::ArrowClockwise)
                    .label(t(cx, action))
                    .small()
                    .primary()
                    .loading(busy)
                    .disabled(busy)
                    .on_click(|_, _, cx| install(cx))
            }))
            .text_color(theme.foreground)
            .into_any_element(),
    )
}
