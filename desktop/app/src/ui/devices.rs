//! The user's other devices: what each is playing, controls for it, and moving
//! playback between them and here.

use std::time::{Duration, Instant};

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, Size, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::nowplaying::{Action as Command, Device, RemoteState};

use crate::i18n::{t, tf};
use crate::icons::Ph;
use crate::session::Session;
use crate::settings::Settings;
use crate::ui::{Labelled as _, clock, cover};

/// The other devices, kept up to date for every view that shows them.
pub struct Devices {
    state: RemoteState,
    _watch: Task<()>,
    _tick: Task<()>,
}

#[derive(Clone)]
struct Shared(Entity<Devices>);

impl Global for Shared {}

impl Devices {
    /// The list for this session; made when the shell opens.
    pub fn start(window: &mut Window, cx: &mut App) {
        let devices = cx.new(|cx| Self::new(window, cx));
        cx.set_global(Shared(devices));
    }

    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut updates = cx.global::<Session>().remote().subscribe();
        let state = updates.borrow().clone();
        let _watch = cx.spawn_in(window, async move |this, cx| {
            let mut seen: Option<Instant> = None;
            while updates.changed().await.is_ok() {
                let state = updates.borrow_and_update().clone();
                let notice = state.notice.clone().filter(|n| Some(n.at) != seen);
                if let Some(notice) = &notice {
                    seen = Some(notice.at);
                }
                let updated = this.update_in(cx, |devices, window, cx| {
                    devices.state = state;
                    if let Some(notice) = notice {
                        let note = if notice.is_error {
                            Notification::error(notice.text)
                        } else {
                            Notification::info(notice.text)
                        };
                        window.push_notification(note, cx);
                    }
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        });
        // Their positions move between reports.
        let _tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let ticked = this.update(cx, |devices, cx| {
                    if devices.state.devices.iter().any(|d| d.playing) {
                        cx.notify();
                    }
                });
                if ticked.is_err() {
                    break;
                }
            }
        });
        Self {
            state,
            _watch,
            _tick,
        }
    }

    fn row(&self, index: usize, device: &Device, playing_here: bool, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let busy = device.episode().is_some();
        let settings = cx.global::<Settings>();
        let (back, forward) = (settings.skip_back(), settings.skip_forward());
        // Only what the device says it takes.
        let control = |name: &'static str, icon: Ph, label: SharedString, action: Command| {
            let needs = match &action {
                Command::Play => "play",
                Command::Pause => "pause",
                Command::SkipBack(_) => "skip_back",
                Command::SkipForward(_) => "skip_forward",
                _ => "",
            };
            let target = device.device_id.clone();
            (needs.is_empty() || device.supports(needs)).then(|| {
                Button::new((name, index))
                    .icon(icon)
                    .ghost()
                    .small()
                    .labelled(label)
                    .on_click(move |_, _, cx| {
                        cx.global::<Session>()
                            .remote()
                            .command(&target, action.clone())
                    })
            })
        };
        let position = self.state.live_position(device, Instant::now()).as_secs();
        let icon = icon(&device.device_type);
        v_flex()
            .gap_2()
            .p_3()
            .rounded(theme.radius_lg)
            .bg(theme.muted.opacity(0.5))
            .child(
                h_flex()
                    .gap_2()
                    .child(Icon::new(icon).small().text_color(muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(device.label().to_string()),
                    )
                    .when(!busy, |row| {
                        row.child(div().text_xs().text_color(muted).child(t(
                            cx,
                            if device.in_use {
                                "devices.in_use"
                            } else {
                                "devices.idle"
                            },
                        )))
                    }),
            )
            .when(busy, |col| {
                col.child(
                    h_flex()
                        .gap_3()
                        .child(cover(
                            ("device-art", index),
                            &device.artwork_url,
                            px(40.),
                            cx,
                        ))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(div().text_sm().truncate().child(device.title.clone()))
                                .child(div().text_xs().text_color(muted).child(
                                    if device.duration_sec > 0.0 {
                                        format!(
                                            "{} / {}",
                                            clock(position),
                                            clock(device.duration_sec as u64)
                                        )
                                    } else {
                                        clock(position)
                                    },
                                )),
                        ),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .children(control(
                            "device-back",
                            Ph::ArrowCounterClockwise,
                            tf(cx, "player.skip_back", &[("seconds", &back.as_secs())]),
                            Command::SkipBack(back),
                        ))
                        .children(if device.playing {
                            control(
                                "device-play",
                                Ph::Pause,
                                t(cx, "player.pause"),
                                Command::Pause,
                            )
                        } else {
                            control("device-play", Ph::Play, t(cx, "player.play"), Command::Play)
                        })
                        .children(control(
                            "device-forward",
                            Ph::ArrowClockwise,
                            tf(
                                cx,
                                "player.skip_forward",
                                &[("seconds", &forward.as_secs())],
                            ),
                            Command::SkipForward(forward),
                        ))
                        .child(div().flex_1())
                        .child({
                            let source = device.clone();
                            Button::new(("play-here", index))
                                .label(t(cx, "devices.play_here"))
                                .outline()
                                .small()
                                .on_click(move |_, _, cx| {
                                    cx.global::<Session>().remote().play_here(&source)
                                })
                        }),
                )
            })
            .when(playing_here && device.supports("play_episode"), |col| {
                let target = device.device_id.clone();
                col.child(
                    Button::new(("send-to", index))
                        .label(tf(cx, "devices.send_to", &[("name", &device.label())]))
                        .ghost()
                        .small()
                        .on_click(move |_, _, cx| {
                            cx.global::<Session>().remote().send_playback_to(&target)
                        }),
                )
            })
            .into_any_element()
    }
}

impl Render for Devices {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let playing_here = cx
            .try_global::<Session>()
            .is_some_and(|s| s.playback().get_state().current_episode.is_some());
        let muted = cx.theme().muted_foreground;
        let devices = &self.state.devices;
        v_flex()
            .id("devices")
            .w(px(320.))
            .max_h(px(440.))
            .overflow_y_scroll()
            .gap_2()
            .child(
                div()
                    .px_1()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t(cx, "devices.title")),
            )
            .children(
                devices
                    .iter()
                    .enumerate()
                    .map(|(i, device)| self.row(i, device, playing_here, cx)),
            )
            .when(devices.is_empty(), |col| {
                col.child(
                    div()
                        .px_1()
                        .pb_1()
                        .text_sm()
                        .text_color(muted)
                        .child(t(cx, "devices.none")),
                )
            })
    }
}

/// What a device is, from its own free-form word for it.
fn icon(device_type: &str) -> Ph {
    match device_type.to_ascii_lowercase().as_str() {
        "ios" | "android" | "mobile" => Ph::DeviceMobile,
        "web" => Ph::Globe,
        "speaker" => Ph::SpeakerHigh,
        _ => Ph::Monitor,
    }
}

/// The devices that can be asked to play something now, for "Play on".
pub fn online(cx: &App) -> Vec<Device> {
    let Some(shared) = cx.try_global::<Shared>() else {
        return Vec::new();
    };
    let devices = shared.0.read(cx).state.devices.iter();
    devices
        .filter(|d| d.supports("play_episode"))
        .cloned()
        .collect()
}

/// Opens the list. Coloured while another device plays.
pub fn button(id: &'static str, size: Size, cx: &App) -> Option<AnyElement> {
    let devices = cx.try_global::<Shared>()?.0.clone();
    let active = devices.read(cx).state.devices.iter().any(|d| d.playing);
    let accent = crate::theme::accent(cx);
    Some(
        Popover::new(id)
            .anchor(Anchor::BottomRight)
            .trigger(
                Button::new((id, 0usize))
                    .icon(Icon::new(Ph::Devices).when(active, |i| i.text_color(accent)))
                    .ghost()
                    .with_size(size)
                    .labelled(t(cx, "devices.title")),
            )
            .content(move |_, _, _| devices.clone())
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::{Ph, icon};

    #[test]
    fn devices_say_what_they_are_in_any_case() {
        assert_eq!(icon("iOS"), Ph::DeviceMobile);
        assert_eq!(icon("Android"), Ph::DeviceMobile);
        assert_eq!(icon("Web"), Ph::Globe);
        assert_eq!(icon("Speaker"), Ph::SpeakerHigh);
        assert_eq!(icon("Desktop"), Ph::Monitor);
    }
}
