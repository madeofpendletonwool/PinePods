//! One podcast's settings, in a dialog from its page: playback speed, intro and outro
//! skips, trimmed silence, server auto-download and new-episode notifications. Each
//! change is saved as it's made; the player picks them up when an episode starts.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::{ApiError, ApiResult, Podcast, SilenceTrim};

use crate::i18n::{t, tf};
use crate::icons::Ph;
use crate::runtime;
use crate::session::Session;
use crate::ui::Loadable;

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
            .w(px(520.))
            .child(view.clone())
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
}

/// A setting change to send.
#[derive(Clone, Copy)]
enum Save {
    Speed(Option<f64>),
    Skips(i64, i64),
    Trim(SilenceTrim),
    AutoDownload(bool),
    Notifications(bool),
}

pub struct PodcastSettings {
    podcast: Podcast,
    values: Loadable<Values>,
    _load: Task<()>,
}

impl PodcastSettings {
    fn new(podcast: Podcast, cx: &mut Context<Self>) -> Self {
        let api = cx.global::<Session>().api();
        let (id, is_youtube) = (podcast.podcastid, podcast.is_youtube);
        let request = runtime::spawn(async move {
            let details = api.get_play_details(id, is_youtube).await?;
            let trim = api.get_silence_trim(id).await.ok();
            let auto_download = api.get_auto_download(id).await.unwrap_or(false);
            let notifications = api.get_podcast_notifications(id).await.unwrap_or(false);
            Ok::<_, ApiError>(Values {
                speed: details.playback_speed,
                custom_speed: details.playback_speed_customized,
                start_skip: details.start_skip,
                end_skip: details.end_skip,
                trim,
                auto_download,
                notifications,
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
                    && matches!(save, Save::Speed(_) | Save::Skips(..) | Save::Trim(_))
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
            .child(section(t(cx, "podcast_settings.new_episodes"), cx))
            .when(!self.podcast.is_youtube, |col| {
                col.child(row(
                    t(cx, "podcast_settings.auto_download"),
                    Some(t(cx, "podcast_settings.auto_download_body")),
                    toggle("auto-download", values.auto_download, Save::AutoDownload),
                    cx,
                ))
            })
            .child(row(
                t(cx, "podcast_settings.notifications"),
                Some(t(cx, "podcast_settings.notifications_body")),
                toggle("notifications", values.notifications, Save::Notifications),
                cx,
            ))
            .into_any_element()
    }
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
