//! Episodes downloaded to this computer: the core's download manager, mirrored on the
//! UI thread so rows and pages can show progress, plus the actions that drive it.

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::dialog::DialogButtonProps;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::progress::ProgressCircle;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, WindowExt as _, h_flex};
use gpui_kit::*;
use pinepods_core::api::{Episode, EpisodeKey};
use pinepods_core::downloads::{Downloads, Snapshot, Status};

use crate::i18n::{t, tf};
use crate::icons::{Fill, Ph};

/// What a menu entry or button does when clicked.
pub type MenuAction = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct LocalDownloads {
    handle: Downloads,
    snapshot: Snapshot,
    _watch: Task<()>,
}

/// Where an episode stands on this computer.
pub enum LocalState {
    None,
    Active(Status),
    Done,
}

impl LocalDownloads {
    fn new(handle: Downloads, cx: &mut Context<Self>) -> Self {
        let mut updates = handle.subscribe();
        let snapshot = updates.borrow().clone();
        let _watch = cx.spawn(async move |this, cx| {
            while updates.changed().await.is_ok() {
                let snapshot = updates.borrow_and_update().clone();
                if this
                    .update(cx, |downloads, cx| {
                        downloads.snapshot = snapshot;
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            handle,
            snapshot,
            _watch,
        }
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    pub fn handle(&self) -> &Downloads {
        &self.handle
    }

    pub fn state(&self, key: EpisodeKey) -> LocalState {
        if self.snapshot.entry(key).is_some() {
            LocalState::Done
        } else if let Some(active) = self.snapshot.active(key) {
            LocalState::Active(active.status.clone())
        } else {
            LocalState::None
        }
    }
}

struct Local(Entity<LocalDownloads>);

impl Global for Local {}

/// Starts mirroring `downloads` for the session's views.
pub fn init(downloads: Downloads, cx: &mut App) {
    let set_delete = cx
        .global::<crate::settings::Settings>()
        .delete_downloads_after_playing;
    downloads.set_delete_after_playing(set_delete);
    let entity = cx.new(|cx| LocalDownloads::new(downloads, cx));
    cx.set_global(Local(entity));
    dev_download(cx);
    dev_play(cx);
}

/// `PINEPODS_DEV_PLAY_DOWNLOAD=1` plays the newest download, muted, at startup.
fn dev_play(cx: &mut App) {
    if std::env::var("PINEPODS_DEV_PLAY_DOWNLOAD").is_err() {
        return;
    }
    let Some(entry) = get(cx).and_then(|e| e.read(cx).snapshot.done.first().cloned()) else {
        return;
    };
    let playback = cx.global::<crate::session::Session>().playback();
    let _ = playback.set_volume(0.0);
    let _ = playback.play_episode(entry.episode);
}

pub fn clear(cx: &mut App) {
    if cx.has_global::<Local>() {
        cx.remove_global::<Local>();
    }
}

pub fn get(cx: &App) -> Option<Entity<LocalDownloads>> {
    cx.try_global::<Local>().map(|l| l.0.clone())
}

/// Where `key` stands; reading it here makes the caller's view redraw on changes.
pub fn state(key: EpisodeKey, cx: &App) -> LocalState {
    match get(cx) {
        Some(entity) => entity.read(cx).state(key),
        None => LocalState::None,
    }
}

fn handle(cx: &App) -> Option<Downloads> {
    get(cx).map(|e| e.read(cx).handle.clone())
}

pub fn download(episode: Episode, window: &mut Window, cx: &mut App) {
    let Some(downloads) = handle(cx) else {
        return;
    };
    downloads.download(episode);
    window.push_notification(Notification::info(t(cx, "downloads.started")), cx);
}

/// Downloads several episodes, skipping the ones already here or on their way.
pub fn download_many(episodes: Vec<Episode>, window: &mut Window, cx: &mut App) {
    let Some(downloads) = handle(cx) else {
        return;
    };
    for episode in episodes {
        if matches!(state(episode.key(), cx), LocalState::None) {
            downloads.download(episode);
        }
    }
    window.push_notification(Notification::info(t(cx, "downloads.started")), cx);
}

pub fn cancel(key: EpisodeKey, cx: &mut App) {
    if let Some(downloads) = handle(cx) {
        downloads.cancel(key);
    }
}

pub fn retry(key: EpisodeKey, cx: &mut App) {
    if let Some(downloads) = handle(cx) {
        downloads.retry(key);
    }
}

pub fn delete(key: EpisodeKey, window: &mut Window, cx: &mut App) {
    let Some(downloads) = handle(cx) else {
        return;
    };
    downloads.delete(key);
    window.push_notification(Notification::success(t(cx, "downloads.deleted")), cx);
}

pub fn confirm_delete_all(window: &mut Window, cx: &mut App) {
    window.open_alert_dialog(cx, move |alert, _, cx| {
        alert
            .confirm()
            .title(t(cx, "downloads.delete_all_title"))
            .description(t(cx, "downloads.delete_all_body"))
            .button_props(
                DialogButtonProps::default()
                    .ok_text(t(cx, "downloads.delete_all"))
                    .ok_variant(ButtonVariant::Danger)
                    .cancel_text(t(cx, "common.cancel")),
            )
            .on_ok(move |_, window, cx| {
                if let Some(downloads) = handle(cx) {
                    downloads.delete_all();
                    window.push_notification(
                        Notification::success(t(cx, "downloads.deleted_all")),
                        cx,
                    );
                }
                true
            })
    });
}

/// `340 MB`, `1.2 GB`.
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1000.0;
    let b = bytes as f64;
    if b >= KB * KB * KB {
        format!("{:.1} GB", b / (KB * KB * KB))
    } else if b >= KB * KB {
        format!("{:.0} MB", b / (KB * KB))
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// A status line for an unfinished download.
pub fn status_text(status: &Status, cx: &App) -> SharedString {
    match status {
        Status::Queued => t(cx, "downloads.queued"),
        Status::Downloading { received: 0, .. } => t(cx, "downloads.starting"),
        Status::Downloading { received, .. } => match status.fraction() {
            Some(f) => tf(
                cx,
                "downloads.progress",
                &[("percent", &((f * 100.0) as u32))],
            ),
            None => tf(
                cx,
                "downloads.progress_size",
                &[("size", &format_bytes(*received))],
            ),
        },
        Status::Failed(message) => tf(cx, "downloads.failed", &[("reason", message)]),
    }
}

/// A ring that fills as the download arrives, with an × to cancel it.
pub fn progress_ring(
    id: impl Into<ElementId>,
    key: EpisodeKey,
    status: &Status,
    size: Pixels,
    cx: &App,
) -> AnyElement {
    let accent = crate::theme::accent(cx);
    let tooltip = status_text(status, cx);
    let cancel_label = t(cx, "downloads.cancel");
    let ring = ProgressCircle::new("ring")
        .with_size(size)
        .color(accent)
        .loading(status.fraction().is_none())
        .value(status.fraction().unwrap_or(0.0) * 100.0)
        .child(
            Icon::new(Ph::X)
                .size(size * 0.4)
                .text_color(cx.theme().muted_foreground),
        );
    div()
        .id(id.into())
        .flex_shrink_0()
        .cursor_pointer()
        .rounded_full()
        .hover(|d| d.bg(cx.theme().list_hover))
        .tooltip(move |window, cx| {
            Tooltip::new(format!("{tooltip} · {cancel_label}")).build(window, cx)
        })
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            cancel(key, cx)
        })
        .child(ring)
        .into_any_element()
}

/// What an episode row shows about this computer's copy: progress while downloading,
/// a warning to retry a failure, a mark once it's here. Nothing otherwise.
pub fn row_indicator(episode: &Episode, cx: &App) -> Option<AnyElement> {
    let key = episode.key();
    let id = crate::ui::episode_ui_id(key);
    match state(key, cx) {
        LocalState::None => None,
        LocalState::Done => {
            let tip = t(cx, "downloads.on_computer");
            let accent = crate::theme::accent(cx);
            // The size of the progress ring it replaces.
            Some(
                div()
                    .id(("local-done", id))
                    .flex_shrink_0()
                    .size(px(26.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(accent.opacity(0.16))
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .child(Icon::new(Fill(Ph::Laptop)).size(px(16.)).text_color(accent))
                    .into_any_element(),
            )
        }
        LocalState::Active(Status::Failed(message)) => {
            let tip = format!(
                "{} · {}",
                tf(cx, "downloads.failed", &[("reason", &message)]),
                t(cx, "downloads.retry")
            );
            Some(
                div()
                    .id(("local-failed", id))
                    .flex_shrink_0()
                    .cursor_pointer()
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .on_click(move |_, _, cx| retry(key, cx))
                    .child(
                        Icon::new(Ph::WarningCircle)
                            .small()
                            .text_color(cx.theme().danger),
                    )
                    .into_any_element(),
            )
        }
        LocalState::Active(status) => {
            Some(progress_ring(("local-ring", id), key, &status, px(26.), cx))
        }
    }
}

/// The ⋯ menu's entry for this computer's copy: label, icon and what it does.
pub fn menu_item(episode: &Episode, cx: &App) -> (SharedString, Ph, MenuAction) {
    let key = episode.key();
    match state(key, cx) {
        LocalState::Done => (
            t(cx, "downloads.delete"),
            Ph::Trash,
            Rc::new(move |window, cx| delete(key, window, cx)),
        ),
        LocalState::Active(Status::Failed(_)) => (
            t(cx, "downloads.retry"),
            Ph::ArrowClockwise,
            Rc::new(move |_, cx| retry(key, cx)),
        ),
        LocalState::Active(_) => (
            t(cx, "downloads.cancel"),
            Ph::XCircle,
            Rc::new(move |_, cx| cancel(key, cx)),
        ),
        LocalState::None => {
            let episode = episode.clone();
            (
                t(cx, "downloads.download"),
                Ph::DownloadSimple,
                Rc::new(move |window, cx| download(episode.clone(), window, cx)),
            )
        }
    }
}

/// The episode page's button for this computer's copy. While downloading it's the
/// progress ring and how far along, with a cancel button.
pub fn episode_button(episode: &Episode, cx: &App) -> AnyElement {
    let key = episode.key();
    match state(key, cx) {
        LocalState::Active(status) if !matches!(status, Status::Failed(_)) => h_flex()
            .gap_2()
            .child(progress_ring("episode-ring", key, &status, px(30.), cx))
            .child(
                Button::new("local-cancel")
                    .label(status_text(&status, cx))
                    .ghost()
                    .tooltip(t(cx, "downloads.cancel"))
                    .on_click(move |_, _, cx| cancel(key, cx)),
            )
            .into_any_element(),
        _ => {
            let (label, icon, run) = menu_item(episode, cx);
            Button::new("local-download")
                .icon(icon)
                .label(label)
                .outline()
                .on_click(move |_, window, cx| run(window, cx))
                .into_any_element()
        }
    }
}

/// `PINEPODS_DEV_DOWNLOAD=N` downloads the first N episodes of the feed at startup, for
/// development and screenshots.
fn dev_download(cx: &mut App) {
    let Some(count) = std::env::var("PINEPODS_DEV_DOWNLOAD")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
    else {
        return;
    };
    let Some(downloads) = handle(cx) else {
        return;
    };
    let api = cx.global::<crate::session::Session>().api();
    cx.background_spawn(crate::runtime::spawn(async move {
        match api.get_recent_episodes().await {
            Ok(episodes) => episodes
                .into_iter()
                .take(count)
                .for_each(|e| downloads.download(e)),
            Err(e) => tracing::warn!("PINEPODS_DEV_DOWNLOAD couldn't load the feed: {e}"),
        }
    }))
    .detach();
}

#[cfg(test)]
mod tests {
    use super::format_bytes;

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(48_000), "48 KB");
        assert_eq!(format_bytes(340_400_000), "340 MB");
        assert_eq!(format_bytes(1_240_000_000), "1.2 GB");
    }
}
