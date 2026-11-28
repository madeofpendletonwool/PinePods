//! The bar along the bottom: what's playing, the transport, the seek bar, speed and
//! volume.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n::t;
use std::time::Duration;

use crate::icons::Ph;
use crate::settings::Settings;
use crate::ui::actions;
use crate::ui::motion::PlayIcon;
use crate::ui::player::Player;
use crate::ui::{clock, cover};

const BAR_HEIGHT: Pixels = px(88.);

const SPEEDS: &[f32] = &[0.75, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];

pub struct PlayerBar {
    player: Entity<Player>,
    seek: Entity<SliderState>,
    volume: Entity<SliderState>,
    /// The seek bar is being dragged, so playback updates don't move it.
    seeking: bool,
    _subscriptions: Vec<Subscription>,
}

impl PlayerBar {
    pub fn new(player: Entity<Player>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let seek = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.001));
        let volume = cx.new(|cx| {
            SliderState::new()
                .min(0.)
                .max(1.)
                .step(0.01)
                .default_value(cx.global::<Settings>().volume)
        });
        let subscriptions = vec![
            cx.observe_in(&player, window, |bar, _, window, cx| bar.sync(window, cx)),
            cx.subscribe_in(
                &seek,
                window,
                |bar, _, event: &SliderEvent, _, cx| match event {
                    SliderEvent::Change(_) => bar.seeking = true,
                    SliderEvent::Release(value) => {
                        bar.seeking = false;
                        let total = bar.player.read(cx).state().total_duration;
                        let target = total.mul_f32(value.start().clamp(0.0, 1.0));
                        if let Some(session) = cx.try_global::<crate::session::Session>() {
                            let _ = session.playback().seek(target);
                        }
                    }
                },
            ),
            cx.subscribe_in(
                &volume,
                window,
                |_, _, event: &SliderEvent, _, cx| match event {
                    SliderEvent::Change(value) => {
                        if let Some(session) = cx.try_global::<crate::session::Session>() {
                            let _ = session.playback().set_volume(value.start());
                        }
                    }
                    SliderEvent::Release(value) => actions::set_volume(value.start(), cx),
                },
            ),
        ];
        Self {
            player,
            seek,
            volume,
            seeking: false,
            _subscriptions: subscriptions,
        }
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.seeking {
            let state = self.player.read(cx).state();
            let total = state.total_duration.as_secs_f32();
            let fraction = if total > 0.0 {
                state.current_position.as_secs_f32() / total
            } else {
                0.0
            };
            self.seek.update(cx, |seek, cx| {
                seek.set_value(fraction.clamp(0.0, 1.0), window, cx)
            });
        }
        cx.notify();
    }
}

fn speed_label(speed: f32) -> String {
    let text = format!("{speed:.2}");
    format!("{}×", text.trim_end_matches('0').trim_end_matches('.'))
}

impl Render for PlayerBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let player = self.player.read(cx);
        let state = player.state().clone();
        let playing = player.is_playing();
        let loading = player.is_loading();
        let theme = cx.theme();
        let muted = theme.muted_foreground;

        let Some(episode) = state.current_episode.clone() else {
            return div().into_any_element();
        };

        let position = state.current_position.as_secs();
        let total = state.total_duration.as_secs();
        let speed = state.speed;
        let settings = cx.global::<Settings>();
        let (back, forward) = (settings.skip_back_secs, settings.skip_forward_secs);
        let volume_icon = if state.volume <= 0.001 {
            Ph::SpeakerX
        } else if state.volume < 0.5 {
            Ph::SpeakerLow
        } else {
            Ph::SpeakerHigh
        };

        let now_playing = h_flex()
            .id("now-playing")
            .w(px(300.))
            .cursor_pointer()
            .on_click(|_, window, cx| {
                window.dispatch_action(Box::new(actions::ToggleNowPlaying), cx)
            })
            .flex_shrink_0()
            .gap_3()
            .child(cover("player-art", &episode.episode_artwork, px(56.), cx))
            .child(
                v_flex()
                    .min_w_0()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(episode.episode_title.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .truncate()
                            .child(episode.podcast_name.clone().unwrap_or_default()),
                    ),
            );

        let play_button = Button::new("play-pause")
            .rounded_full()
            .primary()
            .large()
            .tooltip(t(
                cx,
                if playing {
                    "player.pause"
                } else {
                    "player.play"
                },
            ))
            .map(|button| {
                if loading {
                    button.child(Spinner::new().color(theme.primary_foreground))
                } else {
                    button.child(PlayIcon::new(
                        "bar-play-icon",
                        playing,
                        px(20.),
                        theme.primary_foreground,
                    ))
                }
            })
            .on_click(|_, _, cx| actions::toggle_play(cx));

        let transport =
            v_flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap_1()
                .child(
                    h_flex()
                        .gap_3()
                        .child(
                            Button::new("skip-back")
                                .icon(Ph::ArrowCounterClockwise)
                                .ghost()
                                .tooltip(crate::i18n::tf(
                                    cx,
                                    "player.skip_back",
                                    &[("seconds", &back)],
                                ))
                                .on_click(|_, _, cx| actions::skip_back(cx)),
                        )
                        .child(play_button)
                        .child(
                            Button::new("skip-forward")
                                .icon(Ph::ArrowClockwise)
                                .ghost()
                                .tooltip(crate::i18n::tf(
                                    cx,
                                    "player.skip_forward",
                                    &[("seconds", &forward)],
                                ))
                                .on_click(|_, _, cx| actions::skip_forward(cx)),
                        ),
                )
                .child(
                    h_flex()
                        .w_full()
                        .max_w(px(640.))
                        .gap_3()
                        .child(
                            div()
                                .w(px(56.))
                                .text_xs()
                                .text_right()
                                .text_color(muted)
                                .child(clock(position)),
                        )
                        .child(div().flex_1().child(
                            Slider::new(&self.seek).accessibility_label(t(cx, "player.seek")),
                        ))
                        .child(
                            div()
                                .w(px(56.))
                                .text_xs()
                                .text_color(muted)
                                .child(clock(total)),
                        ),
                );

        let extras = h_flex()
            .w(px(300.))
            .flex_shrink_0()
            .justify_end()
            .gap_2()
            .when(state.skips.ads + state.skips.silences > 0, |row| {
                row.child(
                    Icon::new(Ph::Sparkle)
                        .small()
                        .text_color(crate::theme::accent(cx)),
                )
            })
            .child(
                Button::new("speed")
                    .label(speed_label(speed))
                    .ghost()
                    .small()
                    .tooltip(t(cx, "player.speed"))
                    .dropdown_menu(move |menu, _, _| {
                        SPEEDS.iter().fold(menu, |menu, &choice| {
                            menu.item(
                                PopupMenuItem::new(speed_label(choice))
                                    .checked((choice - speed).abs() < 0.01)
                                    .on_click(move |_, _, cx| actions::set_speed(choice, cx)),
                            )
                        })
                    }),
            )
            .child(Icon::new(volume_icon).small().text_color(muted))
            .child(
                div()
                    .w(px(96.))
                    .child(Slider::new(&self.volume).accessibility_label(t(cx, "player.volume"))),
            )
            .child(
                Button::new("expand")
                    .icon(Ph::CaretUp)
                    .ghost()
                    .small()
                    .tooltip(t(cx, "now_playing.open"))
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(actions::ToggleNowPlaying), cx)
                    }),
            );

        let bar = h_flex()
            .w_full()
            .h(BAR_HEIGHT)
            .flex_shrink_0()
            .px_4()
            .gap_6()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.title_bar)
            .child(now_playing)
            .child(transport)
            .child(extras);
        // Rises from the bottom edge the first time something plays.
        div()
            .w_full()
            .flex_shrink_0()
            .overflow_hidden()
            .child(bar)
            .with_animation(
                "player-bar-in",
                Animation::new(Duration::from_millis(420)).with_easing(ease_out_quint()),
                |holder, d| holder.h(BAR_HEIGHT * d),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn speed_labels() {
        assert_eq!(super::speed_label(1.0), "1×");
        assert_eq!(super::speed_label(1.25), "1.25×");
        assert_eq!(super::speed_label(1.5), "1.5×");
    }
}
