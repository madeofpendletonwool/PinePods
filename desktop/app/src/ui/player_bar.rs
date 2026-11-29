//! The bar along the bottom: what's playing, the transport, the seek bar, speed and
//! volume.

use crate::ui::Labelled as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::{Chapter, EpisodeKey};
use pinepods_core::audio::skip::SkipKind;
use pinepods_core::playback::SkipNotice;

use crate::i18n::{t, tf};
use std::time::Duration;

use crate::icons::Ph;
use crate::settings::Settings;
use crate::ui::actions;
use crate::ui::motion::PlayIcon;
use crate::ui::player::Player;
use crate::ui::{clock, cover};

const BAR_HEIGHT: Pixels = px(88.);
/// Below this window width the seek bar gives way to a thin line along the top.
const NARROW: Pixels = px(1080.);
/// How long a skip notice stays up.
const NOTICE_FOR: Duration = Duration::from_millis(3200);

pub(crate) const SPEEDS: &[f32] = &[0.75, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];

pub struct PlayerBar {
    player: Entity<Player>,
    seek: Entity<SliderState>,
    volume: Entity<SliderState>,
    /// The seek bar is being dragged, so playback updates don't move it.
    seeking: bool,
    /// Likewise the volume slider.
    adjusting_volume: bool,
    /// Chapters of the episode playing, for the one under the title.
    chapters: Vec<Chapter>,
    chapters_for: Option<EpisodeKey>,
    /// The skip being announced: its time, and a count that restarts the fade.
    notice: Option<(SkipNotice, usize)>,
    _tasks: Vec<Task<()>>,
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
                |bar, _, event: &SliderEvent, _, cx| match event {
                    SliderEvent::Change(value) => {
                        bar.adjusting_volume = true;
                        if let Some(session) = cx.try_global::<crate::session::Session>() {
                            let _ = session.playback().set_volume(value.start());
                        }
                    }
                    SliderEvent::Release(value) => {
                        bar.adjusting_volume = false;
                        actions::set_volume(value.start(), cx)
                    }
                },
            ),
        ];
        Self {
            player,
            seek,
            volume,
            seeking: false,
            adjusting_volume: false,
            chapters: Vec::new(),
            chapters_for: None,
            notice: None,
            _tasks: Vec::new(),
            _subscriptions: subscriptions,
        }
    }

    /// Fetches the chapters when the episode changes.
    fn load_chapters(&mut self, cx: &mut Context<Self>) {
        let key = self
            .player
            .read(cx)
            .state()
            .current_episode
            .as_ref()
            .map(|e| e.key());
        if key == self.chapters_for {
            return;
        }
        self.chapters_for = key;
        self.chapters.clear();
        let Some(key) = key.filter(|k| !k.is_youtube) else {
            return;
        };
        let api = cx.global::<crate::session::Session>().api();
        let request =
            crate::runtime::spawn(async move { api.get_podcasting2(key.episode_id).await });
        self._tasks.push(cx.spawn(async move |bar, cx| {
            if let Ok(Ok(extras)) = request.await {
                bar.update(cx, |bar, cx| {
                    if bar.chapters_for == Some(key) {
                        bar.chapters = extras.chapters.into_iter().filter(|c| c.toc).collect();
                        cx.notify();
                    }
                })
                .ok();
            }
        }));
    }

    /// Announces a new skip, and takes the notice down after a moment.
    fn note_skip(&mut self, cx: &mut Context<Self>) {
        let Some(last) = self.player.read(cx).state().skips.last else {
            return;
        };
        if self.notice.is_some_and(|(n, _)| n.at == last.at) || last.at.elapsed() > NOTICE_FOR {
            return;
        }
        let count = self.notice.map_or(0, |(_, n)| n) + 1;
        self.notice = Some((last, count));
        self._tasks.retain(|t| !t.is_ready());
        self._tasks.push(cx.spawn(async move |bar, cx| {
            cx.background_executor().timer(NOTICE_FOR).await;
            bar.update(cx, |bar, cx| {
                if bar.notice.is_some_and(|(_, n)| n == count) {
                    bar.notice = None;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn skip_notice(&self, cx: &App) -> Option<AnyElement> {
        let (notice, count) = self.notice?;
        let time = clock(notice.length.as_secs().max(1));
        let text = match notice.kind {
            SkipKind::Ad => tf(cx, "player.skipped_ad", &[("time", &time)]),
            SkipKind::Silence => tf(cx, "player.skipped_silence", &[("time", &time)]),
        };
        let theme = cx.theme();
        let total = NOTICE_FOR.as_secs_f32();
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px(-52.))
                .flex()
                .justify_center()
                .child(
                    h_flex()
                        .gap_2()
                        .px_4()
                        .py_2()
                        .rounded_full()
                        .bg(theme.popover)
                        .border_1()
                        .border_color(theme.border)
                        .shadow_lg()
                        .text_sm()
                        .child(
                            Icon::new(Ph::Sparkle)
                                .small()
                                .text_color(crate::theme::accent(cx)),
                        )
                        .child(text),
                )
                .with_animation(
                    ("skip-notice", count),
                    Animation::new(NOTICE_FOR),
                    move |toast, t| {
                        // In over a fifth of a second, out over the last half second.
                        let secs = t * total;
                        let shown = (secs / 0.2).min(1.).min((total - secs) / 0.5).clamp(0., 1.);
                        toast.opacity(shown).top(px(-52. + 8. * (1. - shown)))
                    },
                )
                .into_any_element(),
        )
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.load_chapters(cx);
        self.note_skip(cx);
        let volume = self.player.read(cx).state().volume;
        if !self.adjusting_volume && (self.volume.read(cx).value().start() - volume).abs() > 0.005 {
            self.volume
                .update(cx, |slider, cx| slider.set_value(volume, window, cx));
        }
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = window.viewport_size().width < NARROW;
        let notice = self.skip_notice(cx);
        let player = self.player.read(cx);
        let state = player.state().clone();
        let playing = player.is_playing();
        let loading = player.is_loading();
        // Silent mid-episode while the network catches up (not the first load).
        let buffering = playing && state.buffering || state.reconnecting.is_some();
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let accent = crate::theme::accent(cx);

        let Some(episode) = state.current_episode.clone() else {
            return div().into_any_element();
        };

        let position = state.current_position.as_secs();
        let total = state.total_duration.as_secs();
        let fraction = if total > 0 {
            (state.current_position.as_secs_f32() / total as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let chapter = self
            .chapters
            .iter()
            .rfind(|c| c.start <= state.current_position.as_secs_f64())
            .map(|c| c.title.clone())
            .filter(|t| !t.trim().is_empty());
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
            .w(if narrow { px(240.) } else { px(300.) })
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
                        crate::ui::title_tooltip(div().id("bar-title"), &episode.episode_title)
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
                    )
                    .when_some(chapter, |col, chapter| {
                        col.child(
                            h_flex()
                                .gap_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(accent)
                                .child(Icon::new(Ph::List).size(px(12.)).flex_shrink_0())
                                .child(div().truncate().child(chapter)),
                        )
                    }),
            );

        let play_button = Button::new("play-pause")
            .rounded_full()
            .primary()
            .large()
            .labelled(t(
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

        let transport = v_flex()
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
                            .labelled(crate::i18n::tf(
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
                            .labelled(crate::i18n::tf(
                                cx,
                                "player.skip_forward",
                                &[("seconds", &forward)],
                            ))
                            .on_click(|_, _, cx| actions::skip_forward(cx)),
                    ),
            )
            .when(!narrow, |col| {
                col.child(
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
                )
            })
            .when(narrow, |col| {
                col.child(div().text_xs().text_color(muted).child(format!(
                    "{} / {}",
                    clock(position),
                    clock(total)
                )))
            })
            .when(buffering, |col| {
                col.child(
                    h_flex()
                        .gap_1()
                        .text_xs()
                        .text_color(muted)
                        .child(Spinner::new().xsmall().color(muted))
                        .child(t(
                            cx,
                            if state.reconnecting.is_some() {
                                "player.reconnecting"
                            } else {
                                "player.buffering"
                            },
                        )),
                )
            });

        let extras = h_flex()
            .w(if narrow { px(220.) } else { px(300.) })
            .flex_shrink_0()
            .justify_end()
            .gap_2()
            .when(
                state.skips.ads + state.skips.silences > 0 && !narrow,
                |row| {
                    row.child(
                        Icon::new(Ph::Sparkle)
                            .small()
                            .text_color(crate::theme::accent(cx)),
                    )
                },
            )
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
                    .labelled(t(cx, "now_playing.open"))
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(actions::ToggleNowPlaying), cx)
                    }),
            );

        let line = narrow.then(|| {
            let line = div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(px(3.))
                .bg(theme.muted)
                .child(div().h_full().bg(accent).w(relative(fraction)));
            if buffering {
                // Pulses while waiting on the network.
                line.with_animation(
                    "buffering-line",
                    Animation::new(Duration::from_millis(1200))
                        .repeat()
                        .with_easing(pulsating_between(0.35, 1.0)),
                    |line, v| line.opacity(v),
                )
                .into_any_element()
            } else {
                line.into_any_element()
            }
        });
        let bar = h_flex()
            .relative()
            .w_full()
            .h(BAR_HEIGHT)
            .flex_shrink_0()
            .px_4()
            .gap_6()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.title_bar)
            .when(narrow, |bar| bar.gap_4())
            .child(now_playing)
            .child(transport)
            .child(extras)
            .children(line);
        // Rises from the bottom edge the first time something plays.
        div()
            .relative()
            .w_full()
            .flex_shrink_0()
            .child(div().w_full().overflow_hidden().child(bar).with_animation(
                "player-bar-in",
                Animation::new(Duration::from_millis(420)).with_easing(ease_out_quint()),
                |holder, d| holder.h(BAR_HEIGHT * d),
            ))
            .children(notice)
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
