//! Playback: skip lengths and media keys on this computer, and the defaults the
//! account keeps for every app (speed, when an episode counts as played, the queue).

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::{ApiError, QueuePosition};

use super::sponsorblock::SponsorBlockRows;
use super::{api, failed, group, load, notify_error, row, send, spinner};
use crate::i18n::{t, tf};
use crate::icons::Ph;
use crate::settings::Settings;
use crate::ui::Loadable;

const SKIP_CHOICES: &[u64] = &[5, 10, 15, 30, 45, 60];
const AUTO_COMPLETE_CHOICES: &[i64] = &[0, 15, 30, 60, 120, 300];
const SPEED_STEP: f64 = 0.1;
const MIN_SPEED: f64 = 0.5;
const MAX_SPEED: f64 = 3.0;

#[derive(Clone, Copy)]
struct Account {
    speed: f64,
    auto_complete: i64,
    queue: QueuePosition,
    auto_queue: bool,
    /// `None` on servers that always carry on.
    play_queue: Option<bool>,
}

#[derive(Clone, Copy)]
enum Change {
    Speed(f64),
    AutoComplete(i64),
    Queue(QueuePosition),
    AutoQueue(bool),
    PlayQueue(bool),
}

pub struct PlaybackSection {
    account: Loadable<Account>,
    sponsors: Entity<SponsorBlockRows>,
    _task: Task<()>,
}

impl PlaybackSection {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let api = api(cx);
        let _task = load(
            cx,
            async move {
                Ok::<_, ApiError>(Account {
                    speed: api.get_default_speed().await?,
                    auto_complete: api.get_auto_complete_seconds().await?,
                    queue: api.get_queue_position().await?,
                    auto_queue: api.get_auto_queue_new_podcasts().await?,
                    play_queue: api.http().get_auto_play_queue().await.ok(),
                })
            },
            |section: &mut Self, result, _| {
                section.account = match result {
                    Ok(account) => Loadable::Ready(account),
                    Err(e) => Loadable::Failed(e),
                }
            },
        );
        Self {
            account: Loadable::Loading,
            sponsors: cx.new(SponsorBlockRows::new),
            _task,
        }
    }

    /// Shows the change at once and saves it; a failure puts it back.
    fn change(&mut self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        let Loadable::Ready(account) = &mut self.account else {
            return;
        };
        let before = *account;
        match change {
            Change::Speed(v) => account.speed = v,
            Change::AutoComplete(v) => account.auto_complete = v,
            Change::Queue(v) => account.queue = v,
            Change::AutoQueue(v) => account.auto_queue = v,
            Change::PlayQueue(v) => account.play_queue = Some(v),
        }
        cx.notify();
        let api = api(cx);
        send(
            window,
            cx,
            async move {
                match change {
                    Change::Speed(v) => api.set_default_speed(v).await,
                    Change::AutoComplete(v) => api.set_auto_complete_seconds(v).await,
                    Change::Queue(v) => api.set_queue_position(v).await,
                    Change::AutoQueue(v) => api.set_auto_queue_new_podcasts(v).await,
                    Change::PlayQueue(v) => api.http().set_auto_play_queue(v).await,
                }
            },
            move |section: &mut Self, result, window, cx| {
                if let Err(e) = result {
                    section.account = Loadable::Ready(before);
                    notify_error(e, window, cx);
                }
            },
        );
    }

    fn account_rows(&self, cx: &mut Context<Self>) -> AnyElement {
        let account = match &self.account {
            Loadable::Loading => return spinner(cx),
            Loadable::Failed(e) => return failed(e, cx),
            Loadable::Ready(account) => *account,
        };
        let page = cx.entity().downgrade();
        let apply = move |change: Change| {
            let page = page.clone();
            move |window: &mut Window, cx: &mut App| {
                page.update(cx, |section, cx| section.change(change, window, cx))
                    .ok();
            }
        };

        let speed = account.speed;
        let step = |dir: f64| ((speed + dir * SPEED_STEP) * 10.0).round() / 10.0;
        let (lower, raise) = (
            apply(Change::Speed(step(-1.0))),
            apply(Change::Speed(step(1.0))),
        );
        let speed_control = h_flex()
            .gap_1()
            .child(
                Button::new("default-speed-down")
                    .icon(Ph::Minus)
                    .ghost()
                    .small()
                    .disabled(speed <= MIN_SPEED + 0.01)
                    .on_click(move |_, window, cx| lower(window, cx)),
            )
            .child(
                div()
                    .w(px(56.))
                    .text_center()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(format!("{speed:.1}×")),
            )
            .child(
                Button::new("default-speed-up")
                    .icon(Ph::Plus)
                    .ghost()
                    .small()
                    .disabled(speed >= MAX_SPEED - 0.01)
                    .on_click(move |_, window, cx| raise(window, cx)),
            );

        let auto_complete_label = |secs: i64, cx: &App| -> SharedString {
            if secs == 0 {
                t(cx, "settings.auto_complete_off")
            } else {
                tf(cx, "settings.seconds", &[("seconds", &secs)])
            }
        };
        let auto_complete = {
            let apply = apply.clone();
            Button::new("auto-complete")
                .label(auto_complete_label(account.auto_complete, cx))
                .small()
                .outline()
                .dropdown_caret(true)
                .dropdown_menu(move |menu, _, cx| {
                    AUTO_COMPLETE_CHOICES.iter().fold(menu, |menu, &secs| {
                        let apply = apply(Change::AutoComplete(secs));
                        menu.item(
                            PopupMenuItem::new(auto_complete_label(secs, cx))
                                .checked(secs == account.auto_complete)
                                .on_click(move |_, window, cx| apply(window, cx)),
                        )
                    })
                })
        };

        let queue_label = |position: QueuePosition, cx: &App| match position {
            QueuePosition::Top => t(cx, "settings.queue_top"),
            QueuePosition::Bottom => t(cx, "settings.queue_bottom"),
        };
        let queue = {
            let apply = apply.clone();
            Button::new("queue-position")
                .label(queue_label(account.queue, cx))
                .small()
                .outline()
                .dropdown_caret(true)
                .dropdown_menu(move |menu, _, cx| {
                    [QueuePosition::Top, QueuePosition::Bottom]
                        .into_iter()
                        .fold(menu, |menu, position| {
                            let apply = apply(Change::Queue(position));
                            menu.item(
                                PopupMenuItem::new(queue_label(position, cx))
                                    .checked(position == account.queue)
                                    .on_click(move |_, window, cx| apply(window, cx)),
                            )
                        })
                })
        };

        let auto_queue = {
            let apply = apply.clone();
            Switch::new("auto-queue-new")
                .checked(account.auto_queue)
                .on_click(move |checked: &bool, window, cx| {
                    apply(Change::AutoQueue(*checked))(window, cx)
                })
        };

        v_flex()
            .gap_3()
            .child(row(
                t(cx, "settings.default_speed"),
                Some(t(cx, "settings.default_speed_description")),
                speed_control,
                cx,
            ))
            .child(row(
                t(cx, "settings.auto_complete"),
                Some(t(cx, "settings.auto_complete_description")),
                auto_complete,
                cx,
            ))
            .child(row(
                t(cx, "settings.queue_position"),
                Some(t(cx, "settings.queue_position_description")),
                queue,
                cx,
            ))
            .child(row(
                t(cx, "settings.auto_queue_new"),
                Some(t(cx, "settings.auto_queue_new_description")),
                auto_queue,
                cx,
            ))
            .when_some(account.play_queue, |col, on| {
                let apply = apply.clone();
                col.child(row(
                    t(cx, "settings.play_queue"),
                    Some(t(cx, "settings.play_queue_description")),
                    Switch::new("play-queue")
                        .checked(on)
                        .on_click(move |on: &bool, window, cx| {
                            apply(Change::PlayQueue(*on))(window, cx)
                        }),
                    cx,
                ))
            })
            .into_any_element()
    }
}

fn skip_menu(id: &'static str, current: u64, forward: bool, cx: &App) -> impl IntoElement {
    Button::new(id)
        .label(tf(cx, "settings.seconds", &[("seconds", &current)]))
        .small()
        .outline()
        .dropdown_caret(true)
        .dropdown_menu(move |menu, _, cx| {
            SKIP_CHOICES.iter().fold(menu, |menu, &secs| {
                menu.item(
                    PopupMenuItem::new(tf(cx, "settings.seconds", &[("seconds", &secs)]))
                        .checked(secs == current)
                        .on_click(move |_, _, cx| {
                            Settings::update(cx, |s| {
                                if forward {
                                    s.skip_forward_secs = secs;
                                } else {
                                    s.skip_back_secs = secs;
                                }
                            });
                            cx.refresh_windows();
                        }),
                )
            })
        })
}

impl Render for PlaybackSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = cx.global::<Settings>().clone();
        v_flex()
            .child(
                group(t(cx, "settings.this_computer"), cx)
                    .child(row(
                        t(cx, "settings.skip_forward"),
                        None,
                        skip_menu("skip-forward", settings.skip_forward_secs, true, cx),
                        cx,
                    ))
                    .child(row(
                        t(cx, "settings.skip_back"),
                        None,
                        skip_menu("skip-back", settings.skip_back_secs, false, cx),
                        cx,
                    ))
                    .child(row(
                        t(cx, "settings.media_keys"),
                        Some(t(cx, "settings.media_keys_description")),
                        Switch::new("media-keys")
                            .checked(settings.media_keys)
                            .on_click(|checked, _, cx| {
                                let on = *checked;
                                Settings::update(cx, |s| s.media_keys = on);
                                cx.refresh_windows();
                            }),
                        cx,
                    ))
                    .child(row(
                        t(cx, "settings.keep_playing"),
                        Some(t(cx, "settings.keep_playing_description")),
                        Switch::new("keep-playing")
                            .checked(settings.keep_playing_on_close)
                            .on_click(|checked, _, cx| {
                                let on = *checked;
                                Settings::update(cx, |s| s.keep_playing_on_close = on);
                                cx.refresh_windows();
                            }),
                        cx,
                    )),
            )
            .child(
                group(t(cx, "settings.every_app"), cx)
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(t(cx, "settings.every_app_description")),
                    )
                    .child(self.account_rows(cx)),
            )
            .child(self.sponsors.clone())
    }
}
