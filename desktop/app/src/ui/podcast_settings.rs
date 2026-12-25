//! One podcast's settings, in a dialog from its page: how it plays, where its episodes
//! show up, what happens to new ones, and what the server keeps. Each change is saved as
//! it's made; the player picks them up when an episode starts.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::admin::{AiSwitch, VideoFilter};
use pinepods_core::api::bulk::DeleteAfter;
use pinepods_core::api::{
    ApiError, ApiResult, AutoDelete, AutoQueue, HttpApi, KeepLatest, Podcast, SilenceTrim,
};

use crate::i18n::{t, tf, tn};
use crate::icons::Ph;
use crate::runtime;
use crate::session::Session;
use crate::ui::Loadable;
use crate::ui::form::{self, Field};

const SPEED_STEP: f64 = 0.1;
const MIN_SPEED: f64 = 0.5;
const MAX_SPEED: f64 = 3.0;
const SKIP_STEP: i64 = 5;
const MAX_SKIP: i64 = 600;

/// Opens the settings dialog for `podcast`.
pub fn open(podcast: Podcast, window: &mut Window, cx: &mut App) {
    let title = tf(
        cx,
        "podcast_settings.title",
        &[("name", &podcast.podcastname)],
    );
    let view = cx.new(|cx| PodcastSettings::new(podcast, cx));
    window.open_dialog(cx, move |dialog, _, cx| {
        dialog
            .title(title.clone())
            .w(px(560.))
            .child(
                div()
                    .id("podcast-settings-body")
                    .max_h(px(560.))
                    .overflow_y_scroll()
                    .pr_3()
                    .child(view.clone()),
            )
            .footer(
                DialogFooter::new().child(
                    Button::new("podcast-settings-done")
                        .label(t(cx, "podcast_settings.done"))
                        .primary()
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
    });
}

#[derive(Clone, Copy)]
struct Values {
    speed: f64,
    /// The speed is this podcast's own, not the account default.
    custom_speed: bool,
    start_skip: i64,
    end_skip: i64,
    /// `None` when the server doesn't have the setting.
    trim: Option<SilenceTrim>,
    auto_download: bool,
    notifications: bool,
    favorite: bool,
    more: More,
}

/// Settings newer than some servers; `None` hides one.
#[derive(Clone, Copy, Default)]
struct More {
    in_feed: Option<bool>,
    in_inbox: Option<bool>,
    audio_only: Option<bool>,
    auto_refresh: Option<bool>,
    auto_queue: Option<AutoQueue>,
    play_next: Option<bool>,
    covers: Option<bool>,
    keep: Option<KeepLatest>,
    auto_delete: Option<AutoDelete>,
    delete_after: Option<DeleteAfter>,
    /// Only for YouTube channels.
    video_days: Option<i64>,
    transcribe: Option<bool>,
    find_ads: Option<bool>,
    skip_ads: Option<bool>,
}

/// Highest first, as the server numbers them.
const PRIORITIES: [(i64, &str); 5] = [
    (2, "podcast_settings.priority_highest"),
    (1, "podcast_settings.priority_high"),
    (0, "podcast_settings.priority_normal"),
    (-1, "podcast_settings.priority_low"),
    (-2, "podcast_settings.priority_lowest"),
];

/// How many of its newest episodes a podcast can keep on this computer.
const HERE_CHOICES: [u32; 6] = [0, 1, 3, 5, 10, 20];

/// How many downloads there are to choose from; 0 keeps them all.
pub const KEEP_CHOICES: [i64; 7] = [0, 1, 3, 5, 10, 20, 50];

/// Days until a server download goes; 0 never.
pub const DELETE_DAYS: [i64; 6] = [0, 1, 7, 14, 30, 90];

/// How many days back a channel's videos go; 0 is all of them.
const VIDEO_DAYS: [i64; 6] = [0, 7, 30, 90, 180, 365];

const TRIM_LEVELS: [&str; 3] = [
    "podcast_settings.trim_low",
    "podcast_settings.trim_medium",
    "podcast_settings.trim_high",
];

/// A setting change to send.
#[derive(Clone, Copy)]
enum Save {
    Ai(AiSwitch, bool),
    Speed(Option<f64>),
    Skips(i64, i64),
    Trim(SilenceTrim),
    AutoDownload(bool),
    Notifications(bool),
    Favorite(bool),
    InFeed(bool),
    InInbox(bool),
    AudioOnly(bool),
    AutoRefresh(bool),
    AutoQueue(bool),
    Priority(i64),
    PlayNext(bool),
    Covers(bool),
    /// `None` goes back to the account's.
    Keep(Option<i64>),
    AutoDelete(Option<bool>),
    DeleteAfter(Option<i64>),
    VideoDays(i64),
}

pub struct PodcastSettings {
    podcast: Podcast,
    values: Loadable<Values>,
    _load: Task<()>,
}

impl PodcastSettings {
    /// How many of its newest episodes to keep on this computer.
    fn keep_here(&self, cx: &mut Context<Self>) -> Div {
        let downloads = cx
            .global::<crate::session::Session>()
            .services
            .downloads
            .clone();
        let podcast = self.podcast.podcastid;
        let current = downloads.keep_newest(podcast);
        let choices = HERE_CHOICES
            .iter()
            .map(|n| {
                let label = match n {
                    0 => t(cx, "podcast_settings.here_none"),
                    n => tn(cx, "podcast_settings.here_newest", i64::from(*n)),
                };
                (label, *n == current)
            })
            .collect();
        let view = cx.entity().downgrade();
        v_flex()
            .child(section(t(cx, "settings.this_computer"), cx))
            .child(row(
                t(cx, "podcast_settings.here"),
                Some(t(cx, "podcast_settings.here_body")),
                choice("keep-here", choices, move |i, _, cx| {
                    downloads.set_keep_newest(podcast, HERE_CHOICES[i]);
                    let api = cx.global::<crate::session::Session>().api();
                    let downloads = downloads.clone();
                    drop(crate::runtime::spawn(async move {
                        downloads.sync_newest(api.as_ref()).await
                    }));
                    view.update(cx, |_, cx| cx.notify()).ok();
                }),
                cx,
            ))
    }

    fn new(podcast: Podcast, cx: &mut Context<Self>) -> Self {
        let api = cx.global::<Session>().api();
        let (id, is_youtube) = (podcast.podcastid, podcast.is_youtube);
        let favorite = podcast.is_favorite;
        let ai = crate::ui::episode_edit::ai(cx);
        let request = runtime::spawn(async move {
            let details = api.get_play_details(id, is_youtube).await?;
            let trim = api.get_silence_trim(id).await.ok();
            let auto_download = api.get_auto_download(id).await.unwrap_or(false);
            let notifications = api.get_podcast_notifications(id).await.unwrap_or(false);
            let http = api.http();
            let (in_feed, in_inbox, audio_only, auto_refresh, auto_queue) = futures::join!(
                http.shown_in_feed(id),
                http.shown_in_inbox(id),
                http.plays_audio_only(id),
                http.auto_refresh(id),
                http.auto_queue(id),
            );
            let (play_next, covers, keep, auto_delete, delete_after) = futures::join!(
                http.auto_play_next(id),
                http.uses_podcast_covers(Some(id)),
                http.keep_latest(Some(id)),
                http.auto_delete(Some(id)),
                http.delete_after(Some(id)),
            );
            let video_days = if is_youtube {
                http.video_days(id).await.ok()
            } else {
                None
            };
            // Asked only when the server has AI for it, so the rows hide themselves.
            let ask_ai = |which: AiSwitch, ready: bool| {
                let http = http.clone();
                async move {
                    if ready && !is_youtube {
                        http.ai_switch(id, which).await.ok()
                    } else {
                        None
                    }
                }
            };
            let (transcribe, find_ads, skip_ads) = futures::join!(
                ask_ai(AiSwitch::Transcribe, ai.transcription_ready),
                ask_ai(AiSwitch::FindAds, ai.ad_removal_ready),
                ask_ai(AiSwitch::SkipAds, ai.ad_removal_ready),
            );
            Ok::<_, ApiError>(Values {
                speed: details.playback_speed,
                custom_speed: details.playback_speed_customized,
                start_skip: details.start_skip,
                end_skip: details.end_skip,
                trim,
                auto_download,
                notifications,
                favorite,
                more: More {
                    in_feed: in_feed.ok(),
                    in_inbox: in_inbox.ok(),
                    audio_only: audio_only.ok(),
                    auto_refresh: auto_refresh.ok(),
                    auto_queue: auto_queue.ok(),
                    play_next: play_next.ok(),
                    covers: covers.ok(),
                    keep: keep.ok(),
                    auto_delete: auto_delete.ok(),
                    delete_after: delete_after.ok(),
                    video_days,
                    transcribe,
                    find_ads,
                    skip_ads,
                },
            })
        });
        let _load = cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |view, cx| {
                view.values = match result {
                    Ok(Ok(values)) => Loadable::Ready(values),
                    Ok(Err(e)) => Loadable::Failed(e.to_string().into()),
                    Err(e) => Loadable::Failed(e.to_string().into()),
                };
                cx.notify();
            })
            .ok();
        });
        Self {
            podcast,
            values: Loadable::Loading,
            _load,
        }
    }

    /// Shows `save` at once and sends it; a failure puts the old values back.
    fn change(&mut self, save: Save, window: &mut Window, cx: &mut Context<Self>) {
        let Loadable::Ready(values) = &mut self.values else {
            return;
        };
        let before = *values;
        let more = &mut values.more;
        match save {
            Save::Speed(Some(speed)) => {
                values.speed = speed;
                values.custom_speed = true;
            }
            Save::Speed(None) => values.custom_speed = false,
            Save::Skips(start, end) => {
                values.start_skip = start;
                values.end_skip = end;
            }
            Save::Trim(trim) => values.trim = Some(trim),
            Save::AutoDownload(on) => values.auto_download = on,
            Save::Notifications(on) => values.notifications = on,
            Save::Favorite(on) => values.favorite = on,
            Save::InFeed(on) => more.in_feed = Some(on),
            Save::InInbox(on) => more.in_inbox = Some(on),
            Save::AudioOnly(on) => more.audio_only = Some(on),
            Save::AutoRefresh(on) => more.auto_refresh = Some(on),
            Save::AutoQueue(on) => {
                if let Some(queue) = &mut more.auto_queue {
                    queue.auto_queue = on;
                }
            }
            Save::Priority(priority) => {
                if let Some(queue) = &mut more.auto_queue {
                    queue.priority = Some(priority);
                }
            }
            Save::Ai(which, on) => match which {
                AiSwitch::Transcribe => more.transcribe = Some(on),
                AiSwitch::FindAds => more.find_ads = Some(on),
                AiSwitch::SkipAds => more.skip_ads = Some(on),
            },
            Save::PlayNext(on) => more.play_next = Some(on),
            Save::Covers(on) => more.covers = Some(on),
            Save::Keep(count) => {
                if let Some(keep) = &mut more.keep {
                    keep.customized = count.is_some();
                    keep.count = count.unwrap_or(keep.count);
                }
            }
            Save::DeleteAfter(days) => {
                if let Some(after) = &mut more.delete_after {
                    after.customized = days.is_some();
                    after.days = days.unwrap_or(after.days);
                }
            }
            Save::VideoDays(days) => more.video_days = Some(days),
            Save::AutoDelete(on) => {
                if let Some(delete) = &mut more.auto_delete {
                    delete.customized = on.is_some();
                    delete.enabled = on.unwrap_or(delete.enabled);
                }
            }
        }
        cx.notify();
        let api = cx.global::<Session>().api();
        let (id, is_youtube) = (self.podcast.podcastid, self.podcast.is_youtube);
        let request = runtime::spawn(async move {
            let result: ApiResult<()> = match save {
                Save::Speed(speed) => api.set_podcast_speed(id, speed).await,
                Save::Skips(start, end) => api.set_skip_times(id, start, end).await,
                Save::Trim(trim) => api.set_silence_trim(id, trim).await,
                Save::AutoDownload(on) => api.set_auto_download(id, on).await,
                Save::Notifications(on) => api.set_podcast_notifications(id, on).await,
                Save::Favorite(on) => api.http().set_favorite(id, on).await,
                Save::InFeed(on) => api.http().show_in_feed(id, on).await,
                Save::InInbox(on) => api.http().show_in_inbox(id, on).await,
                Save::AudioOnly(on) => api.http().play_audio_only(id, on).await,
                Save::AutoRefresh(on) => api.http().set_auto_refresh(id, on).await,
                Save::AutoQueue(on) => api.http().set_auto_queue(id, on).await,
                Save::Priority(p) => api.http().set_priority(id, p).await,
                Save::Ai(which, on) => api.http().set_ai_switch(id, which, on).await,
                Save::PlayNext(on) => api.http().set_auto_play_next(id, on).await,
                Save::Covers(on) => api.http().use_podcast_covers(Some(id), on).await,
                Save::Keep(count) => api.http().set_podcast_keep_latest(id, count).await,
                Save::AutoDelete(on) => api.http().set_podcast_auto_delete(id, on).await,
                Save::DeleteAfter(days) => api.http().set_podcast_delete_after(id, days).await,
                Save::VideoDays(days) => api.http().set_video_days(id, days).await,
            };
            // Going back to the default speed: show the speed it falls back to.
            let fallback = match (&result, save) {
                (Ok(()), Save::Speed(None)) => api
                    .get_play_details(id, is_youtube)
                    .await
                    .ok()
                    .map(|d| d.playback_speed),
                _ => None,
            };
            result.map(|()| fallback)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = request
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            this.update_in(cx, |view, window, cx| {
                // An episode of this podcast that's playing picks the change up now.
                if result.is_ok()
                    && matches!(
                        save,
                        Save::Speed(_) | Save::Skips(..) | Save::Trim(_) | Save::AudioOnly(_)
                    )
                {
                    let _ = cx
                        .global::<Session>()
                        .playback()
                        .podcast_settings_changed(id);
                }
                match result {
                    Ok(Some(speed)) => {
                        if let Loadable::Ready(values) = &mut view.values {
                            values.speed = speed;
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        view.values = Loadable::Ready(before);
                        window.push_notification(
                            Notification::error(e).title(t(cx, "common.something_went_wrong")),
                            cx,
                        );
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/// A labelled row: what it is on the left, the control on the right.
fn row(
    label: SharedString,
    description: Option<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> Div {
    h_flex()
        .w_full()
        .gap_4()
        .py_2()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(label))
                .when_some(description, |col, d| {
                    col.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(d),
                    )
                }),
        )
        .child(control)
}

/// A button that names the current choice and drops down the others.
pub fn choice(
    id: &'static str,
    choices: Vec<(SharedString, bool)>,
    on_pick: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let on_pick = std::rc::Rc::new(on_pick);
    let current = choices
        .iter()
        .find(|(_, on)| *on)
        .map(|(label, _)| label.clone())
        .unwrap_or_default();
    Button::new(id)
        .label(current)
        .small()
        .outline()
        .dropdown_caret(true)
        .dropdown_menu(move |menu, _, _| {
            choices
                .iter()
                .enumerate()
                .fold(menu, |menu, (i, (label, on))| {
                    let on_pick = on_pick.clone();
                    menu.item(
                        PopupMenuItem::new(label.clone())
                            .checked(*on)
                            .on_click(move |_, window, cx| on_pick(i, window, cx)),
                    )
                })
        })
}

pub fn delete_label(days: i64, cx: &App) -> SharedString {
    if days == 0 {
        t(cx, "podcast_settings.delete_never")
    } else {
        tn(cx, "podcast_settings.delete_days", days)
    }
}

pub fn keep_label(count: i64, cx: &App) -> SharedString {
    if count == 0 {
        t(cx, "podcast_settings.keep_all")
    } else {
        crate::i18n::tn(cx, "podcast_settings.keep_count", count)
    }
}

/// − value +, for numbers changed in steps.
fn stepper(
    id: &'static str,
    value: SharedString,
    can_lower: bool,
    can_raise: bool,
    on_step: impl Fn(i32, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let on_step = std::rc::Rc::new(on_step);
    let lower = on_step.clone();
    h_flex()
        .gap_1()
        .child(
            Button::new((id, 0usize))
                .icon(Ph::Minus)
                .ghost()
                .small()
                .disabled(!can_lower)
                .on_click(move |_, window, cx| lower(-1, window, cx)),
        )
        .child(
            div()
                .w(px(64.))
                .text_center()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().foreground)
                .child(value),
        )
        .child(
            Button::new((id, 1usize))
                .icon(Ph::Plus)
                .ghost()
                .small()
                .disabled(!can_raise)
                .on_click(move |_, window, cx| on_step(1, window, cx)),
        )
}

fn seconds(value: i64, cx: &App) -> SharedString {
    tf(cx, "podcast_settings.seconds", &[("seconds", &value)])
}

impl Render for PodcastSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let values = match &self.values {
            Loadable::Loading => {
                return h_flex()
                    .h(px(160.))
                    .justify_center()
                    .child(Spinner::new().color(crate::theme::accent(cx)))
                    .into_any_element();
            }
            Loadable::Failed(message) => {
                return div()
                    .py_4()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(message.clone())
                    .into_any_element();
            }
            Loadable::Ready(values) => *values,
        };
        let page = cx.entity().downgrade();
        let send = move |save: Save| {
            let page = page.clone();
            move |window: &mut Window, cx: &mut App| {
                page.update(cx, |view, cx| view.change(save, window, cx))
                    .ok();
            }
        };

        let speed_send = send.clone();
        let speed = values.speed;
        let speed_control = h_flex()
            .gap_2()
            .when(values.custom_speed, |row| {
                let reset = send(Save::Speed(None));
                row.child(
                    Button::new("speed-default")
                        .label(t(cx, "podcast_settings.use_default"))
                        .ghost()
                        .xsmall()
                        .on_click(move |_, window, cx| reset(window, cx)),
                )
            })
            .child(stepper(
                "speed",
                format!("{speed:.1}×").into(),
                speed > MIN_SPEED + 0.01,
                speed < MAX_SPEED - 0.01,
                move |step, window, cx| {
                    let next = ((speed + step as f64 * SPEED_STEP) * 10.0).round() / 10.0;
                    speed_send(Save::Speed(Some(next.clamp(MIN_SPEED, MAX_SPEED))))(window, cx)
                },
                cx,
            ));

        let (start, end) = (values.start_skip, values.end_skip);
        let skip_send = send.clone();
        let intro = stepper(
            "intro",
            seconds(start, cx),
            start > 0,
            start < MAX_SKIP,
            move |step, window, cx| {
                let next = (start + step as i64 * SKIP_STEP).clamp(0, MAX_SKIP);
                skip_send(Save::Skips(next, end))(window, cx)
            },
            cx,
        );
        let skip_send = send.clone();
        let outro = stepper(
            "outro",
            seconds(end, cx),
            end > 0,
            end < MAX_SKIP,
            move |step, window, cx| {
                let next = (end + step as i64 * SKIP_STEP).clamp(0, MAX_SKIP);
                skip_send(Save::Skips(start, next))(window, cx)
            },
            cx,
        );

        let toggle = |id: &'static str, on: bool, save: fn(bool) -> Save| {
            let send = send.clone();
            Switch::new(id)
                .checked(on)
                .on_click(move |checked: &bool, window, cx| send(save(*checked))(window, cx))
        };

        let more = values.more;
        let trim_on = values.trim.is_some_and(|trim| trim.enabled);
        v_flex()
            .gap_1()
            .child(section(t(cx, "podcast_settings.playback"), cx))
            .child(row(
                t(cx, "podcast_settings.speed"),
                Some(t(
                    cx,
                    if values.custom_speed {
                        "podcast_settings.speed_custom"
                    } else {
                        "podcast_settings.speed_default"
                    },
                )),
                speed_control,
                cx,
            ))
            .child(row(
                t(cx, "podcast_settings.skip_intro"),
                Some(t(cx, "podcast_settings.skip_intro_body")),
                intro,
                cx,
            ))
            .child(row(
                t(cx, "podcast_settings.skip_outro"),
                Some(t(cx, "podcast_settings.skip_outro_body")),
                outro,
                cx,
            ))
            .when_some(values.trim, |col, trim| {
                col.child(row(
                    t(cx, "podcast_settings.trim_silence"),
                    Some(t(cx, "podcast_settings.trim_silence_body")),
                    {
                        let send = send.clone();
                        Switch::new("trim").checked(trim.enabled).on_click(
                            move |checked: &bool, window, cx| {
                                send(Save::Trim(SilenceTrim {
                                    enabled: *checked,
                                    ..trim
                                }))(window, cx)
                            },
                        )
                    },
                    cx,
                ))
            })
            .when(trim_on, |col| {
                let send = send.clone();
                let trim = values.trim.unwrap_or(SilenceTrim {
                    enabled: true,
                    threshold: 2,
                });
                let levels = TRIM_LEVELS
                    .iter()
                    .enumerate()
                    .map(|(i, key)| (t(cx, key), trim.threshold == i as i64 + 1))
                    .collect();
                col.child(row(
                    t(cx, "podcast_settings.trim_level"),
                    None,
                    choice("trim-level", levels, move |i, window, cx| {
                        send(Save::Trim(SilenceTrim {
                            threshold: i as i64 + 1,
                            ..trim
                        }))(window, cx)
                    }),
                    cx,
                ))
            })
            .when_some(more.play_next, |col, on| {
                col.child(row(
                    t(cx, "podcast_settings.play_next"),
                    Some(t(cx, "podcast_settings.play_next_body")),
                    toggle("play-next", on, Save::PlayNext),
                    cx,
                ))
            })
            .when_some(
                more.audio_only
                    .filter(|_| self.podcast.is_video || self.podcast.is_youtube),
                |col, on| {
                    col.child(row(
                        t(cx, "podcast_settings.audio_only"),
                        Some(t(cx, "podcast_settings.audio_only_body")),
                        toggle("audio-only", on, Save::AudioOnly),
                        cx,
                    ))
                },
            )
            .child(section(t(cx, "podcast_settings.new_episodes"), cx))
            .when_some(more.auto_refresh, |col, on| {
                col.child(row(
                    t(cx, "podcast_settings.auto_refresh"),
                    Some(t(cx, "podcast_settings.auto_refresh_body")),
                    toggle("auto-refresh", on, Save::AutoRefresh),
                    cx,
                ))
            })
            .child(row(
                t(cx, "podcast_settings.notifications"),
                Some(t(cx, "podcast_settings.notifications_body")),
                toggle("notifications", values.notifications, Save::Notifications),
                cx,
            ))
            .when_some(
                more.auto_queue.filter(|_| !self.podcast.is_youtube),
                |col, queue| {
                    let send = send.clone();
                    col.child(row(
                        t(cx, "podcast_settings.auto_queue"),
                        Some(t(cx, "podcast_settings.auto_queue_body")),
                        toggle("auto-queue", queue.auto_queue, Save::AutoQueue),
                        cx,
                    ))
                    .when_some(queue.priority, |col, priority| {
                        let choices = PRIORITIES
                            .iter()
                            .map(|(value, key)| (t(cx, key), *value == priority))
                            .collect();
                        col.child(row(
                            t(cx, "podcast_settings.priority"),
                            Some(t(cx, "podcast_settings.priority_body")),
                            choice("priority", choices, move |i, window, cx| {
                                send(Save::Priority(PRIORITIES[i].0))(window, cx)
                            }),
                            cx,
                        ))
                    })
                },
            )
            .child(self.keep_here(cx))
            .when(!self.podcast.is_youtube, |col| {
                col.child(section(t(cx, "podcast_settings.server_downloads"), cx))
                    .child(row(
                        t(cx, "podcast_settings.auto_download"),
                        Some(t(cx, "podcast_settings.auto_download_body")),
                        toggle("auto-download", values.auto_download, Save::AutoDownload),
                        cx,
                    ))
                    .when_some(more.keep, |col, keep| {
                        let send = send.clone();
                        let mut choices =
                            vec![(t(cx, "podcast_settings.account_choice"), !keep.customized)];
                        choices.extend(
                            KEEP_CHOICES
                                .iter()
                                .map(|&n| (keep_label(n, cx), keep.customized && keep.count == n)),
                        );
                        if keep.customized && !KEEP_CHOICES.contains(&keep.count) {
                            choices.push((keep_label(keep.count, cx), true));
                        }
                        col.child(row(
                            t(cx, "podcast_settings.keep"),
                            Some(t(cx, "podcast_settings.keep_body")),
                            choice("keep", choices, move |i, window, cx| {
                                let count = i
                                    .checked_sub(1)
                                    .map(|i| KEEP_CHOICES.get(i).copied().unwrap_or(keep.count));
                                send(Save::Keep(count))(window, cx)
                            }),
                            cx,
                        ))
                    })
                    .when_some(more.auto_delete, |col, delete| {
                        let send = send.clone();
                        let choices = vec![
                            (t(cx, "podcast_settings.account_choice"), !delete.customized),
                            (
                                t(cx, "podcast_settings.delete_yes"),
                                delete.customized && delete.enabled,
                            ),
                            (
                                t(cx, "podcast_settings.delete_no"),
                                delete.customized && !delete.enabled,
                            ),
                        ];
                        col.child(row(
                            t(cx, "podcast_settings.delete"),
                            Some(t(cx, "podcast_settings.delete_body")),
                            choice("auto-delete", choices, move |i, window, cx| {
                                send(Save::AutoDelete([None, Some(true), Some(false)][i]))(
                                    window, cx,
                                )
                            }),
                            cx,
                        ))
                    })
                    .when_some(more.delete_after, |col, after| {
                        let send = send.clone();
                        let mut days = DELETE_DAYS.to_vec();
                        if after.customized && !days.contains(&after.days) {
                            days.push(after.days);
                        }
                        let mut choices =
                            vec![(t(cx, "podcast_settings.account_choice"), !after.customized)];
                        choices.extend(
                            days.iter().map(|&n| {
                                (delete_label(n, cx), after.customized && after.days == n)
                            }),
                        );
                        col.child(row(
                            t(cx, "podcast_settings.delete_after"),
                            Some(t(cx, "podcast_settings.delete_after_body")),
                            choice("delete-after", choices, move |i, window, cx| {
                                let picked = i.checked_sub(1).map(|i| days[i]);
                                send(Save::DeleteAfter(picked))(window, cx)
                            }),
                            cx,
                        ))
                    })
            })
            .when_some(more.video_days, |col, days| {
                let send = send.clone();
                let mut all = VIDEO_DAYS.to_vec();
                if !all.contains(&days) {
                    all.push(days);
                }
                let choices = all
                    .iter()
                    .map(|&n| {
                        let label = if n == 0 {
                            t(cx, "podcast_settings.video_days_all")
                        } else {
                            tn(cx, "podcast_settings.video_days_last", n)
                        };
                        (label, n == days)
                    })
                    .collect();
                col.child(row(
                    t(cx, "podcast_settings.video_days"),
                    Some(t(cx, "podcast_settings.video_days_body")),
                    choice("video-days", choices, move |i, window, cx| {
                        send(Save::VideoDays(all[i]))(window, cx)
                    }),
                    cx,
                ))
            })
            .when(more.transcribe.is_some(), |col| {
                col.child(section(t(cx, "podcast_settings.ai"), cx))
            })
            .when_some(more.transcribe, |col, on| {
                col.child(row(
                    t(cx, "podcast_settings.transcribe"),
                    Some(t(cx, "podcast_settings.transcribe_body")),
                    toggle("auto-transcribe", on, |on| {
                        Save::Ai(AiSwitch::Transcribe, on)
                    }),
                    cx,
                ))
            })
            .when_some(more.find_ads, |col, on| {
                col.child(row(
                    t(cx, "podcast_settings.find_ads"),
                    Some(t(cx, "podcast_settings.find_ads_body")),
                    toggle("auto-find-ads", on, |on| Save::Ai(AiSwitch::FindAds, on)),
                    cx,
                ))
            })
            .when_some(more.skip_ads, |col, on| {
                col.child(row(
                    t(cx, "podcast_settings.skip_ads"),
                    Some(t(cx, "podcast_settings.skip_ads_body")),
                    toggle("auto-skip-ads", on, |on| Save::Ai(AiSwitch::SkipAds, on)),
                    cx,
                ))
            })
            .when(self.podcast.is_youtube, |col| {
                let podcast = self.podcast.podcastid;
                col.child(row(
                    t(cx, "podcast_settings.video_filter"),
                    Some(t(cx, "podcast_settings.video_filter_body")),
                    Button::new("video-filter")
                        .label(t(cx, "podcast_settings.video_filter_open"))
                        .small()
                        .outline()
                        .on_click(move |_, window, cx| video_filter(podcast, window, cx)),
                    cx,
                ))
            })
            .child(section(t(cx, "podcast_settings.library"), cx))
            .child(row(
                t(cx, "podcast_settings.favorite"),
                Some(t(cx, "podcast_settings.favorite_body")),
                toggle("favorite", values.favorite, Save::Favorite),
                cx,
            ))
            .when_some(more.in_feed, |col, on| {
                col.child(row(
                    t(cx, "podcast_settings.in_feed"),
                    Some(t(cx, "podcast_settings.in_feed_body")),
                    toggle("in-feed", on, Save::InFeed),
                    cx,
                ))
            })
            .when_some(more.in_inbox, |col, on| {
                col.child(row(
                    t(cx, "podcast_settings.in_inbox"),
                    Some(t(cx, "podcast_settings.in_inbox_body")),
                    toggle("in-inbox", on, Save::InInbox),
                    cx,
                ))
            })
            .when_some(more.covers, |col, on| {
                col.child(row(
                    t(cx, "podcast_settings.covers"),
                    Some(t(cx, "podcast_settings.covers_body")),
                    toggle("covers", on, Save::Covers),
                    cx,
                ))
            })
            .into_any_element()
    }
}

/// Which of a channel's new videos are added.
fn video_filter(podcast: i64, window: &mut Window, cx: &mut App) {
    let http = crate::ui::request::http(cx);
    let load = http.clone();
    crate::ui::request::ask(
        window,
        cx,
        async move { load.video_filter(podcast).await },
        move |filter, window, cx| {
            let minutes = |value: Option<i64>| value.map(|v| v.to_string()).unwrap_or_default();
            let fields = vec![
                Field::new(
                    t(cx, "podcast_settings.min_minutes"),
                    minutes(filter.min_minutes),
                ),
                Field::new(
                    t(cx, "podcast_settings.max_minutes"),
                    minutes(filter.max_minutes),
                ),
                Field::new(
                    t(cx, "podcast_settings.title_contains"),
                    &filter.title_contains,
                ),
            ];
            let (on, off) = (filter.clone(), http.clone());
            let shorts = if filter.exclude_shorts {
                "podcast_settings.allow_shorts"
            } else {
                "podcast_settings.no_shorts"
            };
            let switch_shorts: form::Extra = (
                t(cx, shorts),
                std::rc::Rc::new(move |window: &mut Window, cx: &mut App| {
                    let filter = VideoFilter {
                        exclude_shorts: !on.exclude_shorts,
                        ..on.clone()
                    };
                    save_video_filter(off.clone(), podcast, filter, window, cx)
                }),
            );
            form::open(
                t(cx, "podcast_settings.video_filter"),
                Some(t(cx, "podcast_settings.video_filter_note")),
                fields,
                Some(switch_shorts),
                window,
                cx,
                move |values, window, cx| {
                    let filter = VideoFilter {
                        min_minutes: values[0].parse().ok(),
                        max_minutes: values[1].parse().ok(),
                        title_contains: values[2].clone(),
                        exclude_shorts: filter.exclude_shorts,
                    };
                    save_video_filter(http.clone(), podcast, filter, window, cx)
                },
            );
        },
    );
}

fn save_video_filter(
    http: HttpApi,
    podcast: i64,
    filter: VideoFilter,
    window: &mut Window,
    cx: &mut App,
) {
    crate::ui::request::ask(
        window,
        cx,
        async move { http.set_video_filter(podcast, &filter).await },
        |(), window, cx| crate::ui::request::notify_done("settings.saved", window, cx),
    );
}

fn section(title: SharedString, cx: &App) -> Div {
    div()
        .pt_3()
        .pb_1()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(title.to_uppercase())
}
