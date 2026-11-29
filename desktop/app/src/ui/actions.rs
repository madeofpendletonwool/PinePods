//! What episode buttons do: play, queue, save, download, mark played. Each sends the
//! request on the Tokio runtime and reports failures as a notification.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;
use pinepods_core::api::{ApiResult, Episode, EpisodeKey};
use pinepods_core::outbox::{self, Outcome};

use crate::i18n::t;
use crate::runtime;
use crate::session::Session;
use crate::settings::Settings;

gpui_kit::actions!(
    player,
    [TogglePlay, SkipForward, SkipBack, VolumeUp, VolumeDown]
);
gpui_kit::actions!(
    app,
    [GoBack, Quit, FocusSearch, ToggleNowPlaying, CloseNowPlaying]
);
gpui_kit::actions!(focus, [FocusNext, FocusPrev, NextRow, PreviousRow]);

/// Tab stops in an episode row: the title, play and the ⋯ menu.
const ROW_STOPS: usize = 3;

/// Tab and Shift-Tab walk every control; the arrows jump a whole episode row.
pub fn bind_focus_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", FocusNext, None),
        KeyBinding::new("shift-tab", FocusPrev, None),
        KeyBinding::new("down", NextRow, Some("EpisodeRow")),
        KeyBinding::new("up", PreviousRow, Some("EpisodeRow")),
    ]);
    cx.on_action(|_: &FocusNext, cx| with_window(cx, |w, cx| w.focus_next(cx)));
    cx.on_action(|_: &FocusPrev, cx| with_window(cx, |w, cx| w.focus_prev(cx)));
    cx.on_action(|_: &NextRow, cx| {
        with_window(cx, |w, cx| (0..ROW_STOPS).for_each(|_| w.focus_next(cx)))
    });
    cx.on_action(|_: &PreviousRow, cx| {
        with_window(cx, |w, cx| (0..ROW_STOPS).for_each(|_| w.focus_prev(cx)))
    });
}

fn with_window(cx: &mut App, f: impl FnOnce(&mut Window, &mut App) + 'static) {
    if let Some(window) = cx.active_window() {
        window.update(cx, |_, window, cx| f(window, cx)).ok();
    }
}

pub fn play(episode: Episode, cx: &mut App) {
    let Some(session) = cx.try_global::<Session>() else {
        return;
    };
    if let Err(e) = session.playback().play_episode(episode) {
        tracing::warn!("couldn't start playback: {e}");
    }
}

pub fn play_from_playlist(episode: Episode, playlist: i64, cx: &mut App) {
    let Some(session) = cx.try_global::<Session>() else {
        return;
    };
    if let Err(e) = session.playback().play_from_playlist(episode, playlist) {
        tracing::warn!("couldn't start playback: {e}");
    }
}

pub fn toggle_play(cx: &mut App) {
    if let Some(session) = cx.try_global::<Session>() {
        let _ = session.playback().toggle_play_pause();
    }
}

pub fn skip_forward(cx: &mut App) {
    let by = cx.global::<Settings>().skip_forward();
    if let Some(session) = cx.try_global::<Session>() {
        let _ = session.playback().skip_forward(by);
    }
}

pub fn skip_back(cx: &mut App) {
    let by = cx.global::<Settings>().skip_back();
    if let Some(session) = cx.try_global::<Session>() {
        let _ = session.playback().skip_backward(by);
    }
}

pub fn set_volume(volume: f32, cx: &mut App) {
    let volume = volume.clamp(0.0, 1.0);
    if let Some(session) = cx.try_global::<Session>() {
        let _ = session.playback().set_volume(volume);
    }
    Settings::update(cx, |s| s.volume = volume);
}

pub fn set_speed(speed: f32, cx: &mut App) {
    if let Some(session) = cx.try_global::<Session>() {
        let _ = session.playback().set_speed(speed);
    }
}

/// An episode change that may fail.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Queue,
    Unqueue,
    /// To the front of the queue.
    QueueTop,
    Save,
    Unsave,
    Download,
    DeleteDownload,
    MarkPlayed,
    MarkUnplayed,
}

impl Change {
    fn done_key(self) -> &'static str {
        match self {
            Change::Queue => "episode.queued",
            Change::Unqueue => "episode.unqueued",
            Change::QueueTop => "episode.moved_to_top",
            Change::Save => "episode.saved",
            Change::Unsave => "episode.unsaved",
            Change::Download => "episode.download_started",
            Change::DeleteDownload => "episode.download_deleted",
            Change::MarkPlayed => "episode.marked_played",
            Change::MarkUnplayed => "episode.marked_unplayed",
        }
    }

    /// The outbox form of a change that can wait for the server. Downloads on the
    /// server need it there and then.
    fn for_outbox(self, episode: EpisodeKey) -> Option<outbox::Change> {
        use outbox::Change as O;
        Some(match self {
            Change::Queue => O::Queued {
                episode,
                queued: true,
            },
            Change::Unqueue => O::Queued {
                episode,
                queued: false,
            },
            Change::QueueTop => O::QueueTop { episode },
            Change::Save => O::Saved {
                episode,
                saved: true,
            },
            Change::Unsave => O::Saved {
                episode,
                saved: false,
            },
            Change::MarkPlayed => O::Played {
                episode,
                played: true,
            },
            Change::MarkUnplayed => O::Played {
                episode,
                played: false,
            },
            Change::Download | Change::DeleteDownload => return None,
        })
    }
}

/// Queues `waiting` in the outbox and sends it. Without the server it stays queued
/// and counts as done: the change is kept and goes once the server is back.
fn send_through_outbox(
    change: Change,
    waiting: outbox::Change,
    window: &mut Window,
    cx: &mut App,
    after: impl FnOnce(bool, &mut Window, &mut App) + 'static,
) {
    let outbox = cx.global::<Session>().services.outbox.clone();
    let id = outbox.push(waiting);
    let offline = crate::offline::is_offline(cx);
    let request = runtime::spawn(async move {
        if !offline {
            outbox.flush().await;
        }
        outbox.outcome(id)
    });
    window
        .spawn(cx, async move |cx| {
            let outcome = request.await.unwrap_or(Outcome::Waiting);
            cx.update(|window, cx| match outcome {
                Outcome::Delivered => {
                    window.push_notification(Notification::success(t(cx, change.done_key())), cx);
                    after(true, window, cx);
                }
                Outcome::Waiting => {
                    window.push_notification(
                        Notification::info(t(cx, "downloads.kept_for_later"))
                            .title(t(cx, change.done_key())),
                        cx,
                    );
                    after(true, window, cx);
                }
                Outcome::Refused(e) => {
                    window.push_notification(
                        Notification::error(e).title(t(cx, "common.something_went_wrong")),
                        cx,
                    );
                    after(false, window, cx);
                }
            })
            .ok();
        })
        .detach();
}

/// Sends `change` for `episode`, notifies in `window`, then runs `after` with whether
/// it worked, so the caller can update what it shows.
pub fn apply(
    change: Change,
    episode: EpisodeKey,
    window: &mut Window,
    cx: &mut App,
    after: impl FnOnce(bool, &mut Window, &mut App) + 'static,
) {
    let Some(session) = cx.try_global::<Session>() else {
        return;
    };
    if let Some(waiting) = change.for_outbox(episode) {
        send_through_outbox(change, waiting, window, cx, after);
        return;
    }
    let api = session.api();
    let request = runtime::spawn(async move {
        let result: ApiResult<()> = match change {
            Change::Queue => api.queue_episode(episode, None).await,
            Change::Unqueue => api.remove_from_queue(episode).await,
            Change::QueueTop => api.queue_bump(episode).await,
            Change::Save => api.save_episode(episode).await,
            Change::Unsave => api.unsave_episode(episode).await,
            Change::Download => api.download_episode(episode).await,
            Change::DeleteDownload => api.delete_download(episode).await,
            Change::MarkPlayed => api.mark_completed(episode).await,
            Change::MarkUnplayed => api.mark_uncompleted(episode).await,
        };
        result.map_err(|e| e.to_string())
    });
    window
        .spawn(cx, async move |cx| {
            let outcome = request.await.map_err(|e| e.to_string()).and_then(|r| r);
            cx.update(|window, cx| match outcome {
                Ok(()) => {
                    window.push_notification(Notification::success(t(cx, change.done_key())), cx);
                    after(true, window, cx);
                }
                Err(e) => {
                    window.push_notification(
                        Notification::error(e).title(t(cx, "common.something_went_wrong")),
                        cx,
                    );
                    after(false, window, cx);
                }
            })
            .ok();
        })
        .detach();
}
