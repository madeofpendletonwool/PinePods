//! What episode buttons do: play, queue, save, download, mark played. Each sends the
//! request on the Tokio runtime and reports failures as a notification.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;
use pinepods_core::api::{ApiResult, Episode, EpisodeKey, PinepodsApi as _};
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
    /// Out of the way everywhere but the podcast's Hidden filter.
    Hide,
    Unhide,
    /// Dealt with, so it leaves the inbox.
    LeaveInbox,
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
            Change::Hide => "episode.hidden",
            Change::Unhide => "episode.unhidden",
            Change::LeaveInbox => "inbox.removed",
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
            Change::Download
            | Change::DeleteDownload
            | Change::Hide
            | Change::Unhide
            | Change::LeaveInbox => return None,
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
            Change::Hide | Change::Unhide => api
                .http()
                .set_hidden(&[episode], change == Change::Hide)
                .await
                .map(|_| ()),
            Change::LeaveInbox => api.http().set_in_inbox(&[episode], false).await.map(|_| ()),
        };
        result.map_err(|e| e.to_string())
    });
    window
        .spawn(cx, async move |cx| {
            let outcome = request.await.map_err(|e| e.to_string()).and_then(|r| r);
            cx.update(|window, cx| match outcome {
                Ok(()) => {
                    if change == Change::Hide {
                        window.push_notification(undo_hide(vec![episode], cx), cx);
                    } else {
                        window
                            .push_notification(Notification::success(t(cx, change.done_key())), cx);
                    }
                    crate::ui::shell::inbox_changed(cx);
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

/// "Hidden", with a button that brings the episodes back.
pub fn undo_hide(episodes: Vec<EpisodeKey>, cx: &App) -> Notification {
    use gpui_kit::component::Sizable as _;
    use gpui_kit::component::button::Button;
    let text = crate::i18n::tn(cx, "episode.hidden_count", episodes.len() as i64);
    Notification::success(text)
        .action(move |_, _, cx| {
            let episodes = episodes.clone();
            Button::new("undo-hide")
                .label(t(cx, "common.undo"))
                .small()
                .on_click(cx.listener(move |note: &mut Notification, _, window, cx| {
                    let http = crate::ui::request::http(cx);
                    let episodes = episodes.clone();
                    note.dismiss(window, cx);
                    crate::ui::request::ask(
                        window,
                        cx,
                        async move { http.set_hidden(&episodes, false).await },
                        |_, _, cx| crate::ui::shell::reload_page(cx),
                    );
                }))
        })
        .autohide(true)
}

/// Does `change` to many episodes at once, then runs `after` if it worked.
pub fn apply_many(
    change: Change,
    episodes: Vec<Episode>,
    window: &mut Window,
    cx: &mut App,
    after: impl FnOnce(&mut Window, &mut App) + 'static,
) {
    let http = crate::ui::request::http(cx);
    let keys: Vec<EpisodeKey> = episodes.iter().map(|e| e.key()).collect();
    let sent = keys.clone();
    let request = async move {
        match change {
            Change::Hide | Change::Unhide => {
                return http
                    .set_hidden(&sent, change == Change::Hide)
                    .await
                    .map(|_| ());
            }
            Change::LeaveInbox => return http.set_in_inbox(&sent, false).await.map(|_| ()),
            _ => {}
        }
        // The rest take podcast episodes and videos apart.
        for is_youtube in [false, true] {
            let ids: Vec<i64> = sent
                .iter()
                .filter(|k| k.is_youtube == is_youtube)
                .map(|k| k.episode_id)
                .collect();
            if ids.is_empty() {
                continue;
            }
            match change {
                Change::Queue => http.bulk_queue(&ids, is_youtube).await?,
                Change::Save => http.bulk_save(&ids, is_youtube).await?,
                Change::Download => http.bulk_download(&ids, is_youtube).await?,
                Change::DeleteDownload => http.bulk_delete_downloads(&ids, is_youtube).await?,
                Change::MarkPlayed => http.mark_all_completed(&ids, is_youtube).await?,
                Change::MarkUnplayed => http.bulk_uncomplete(&ids, is_youtube).await?,
                _ => {
                    for episode_id in ids {
                        let key = EpisodeKey {
                            episode_id,
                            is_youtube,
                        };
                        match change {
                            Change::Unqueue => http.remove_from_queue(key).await?,
                            Change::Unsave => http.unsave_episode(key).await?,
                            _ => {}
                        }
                    }
                }
            }
        }
        Ok(())
    };
    let count = keys.len() as i64;
    crate::ui::request::ask(window, cx, request, move |(), window, cx| {
        let note = if change == Change::Hide {
            undo_hide(keys, cx)
        } else {
            Notification::success(crate::i18n::tn(cx, "select.done", count))
        };
        window.push_notification(note, cx);
        crate::ui::shell::inbox_changed(cx);
        after(window, cx);
    });
}
