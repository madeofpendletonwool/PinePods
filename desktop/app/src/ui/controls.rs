//! Player controls the bar and Now Playing share: the seek bar with its marks, speed,
//! the sleep timer, other devices and the flag that marks a moment.

use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, Size, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::EpisodeKey;
use pinepods_core::api::library::NotesQuery;
use pinepods_core::playback::Sleep;

use crate::i18n::{t, tf};
use crate::icons::Ph;
use crate::session::Session;
use crate::ui::notes::{self, NotesChanged};
use crate::ui::player::Player;
use crate::ui::request::{http, load};
use crate::ui::{Labelled as _, actions, clock};

pub const SPEEDS: &[f32] = &[0.75, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];
const SLEEP_MINUTES: &[u64] = &[5, 10, 15, 30, 45, 60, 90];

/// The slider over the length of the episode, with the user's marks on it.
pub struct SeekBar {
    player: Entity<Player>,
    slider: Entity<SliderState>,
    /// Where the slider is being dragged to, so playback updates don't move it.
    dragged: Option<f32>,
    /// Marks and highlights of the episode playing: start and end in seconds.
    marks: Vec<(f64, Option<f64>)>,
    marks_for: Option<EpisodeKey>,
    _marks: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl SeekBar {
    pub fn new(player: Entity<Player>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let slider = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.0005));
        let _subscriptions = vec![
            cx.observe_in(&player, window, |bar, _, window, cx| bar.sync(window, cx)),
            cx.subscribe(&slider, |bar, _, event: &SliderEvent, cx| match event {
                SliderEvent::Change(value) => {
                    bar.dragged = Some(value.start());
                    cx.notify();
                }
                SliderEvent::Release(value) => {
                    bar.dragged = None;
                    let total = bar.player.read(cx).state().total_duration;
                    let target = total.mul_f32(value.start().clamp(0.0, 1.0));
                    if let Some(session) = cx.try_global::<Session>() {
                        let _ = session.playback().seek(target);
                    }
                }
            }),
            cx.observe_global::<NotesChanged>(|bar, cx| bar.load_marks(cx)),
        ];
        let mut bar = Self {
            player,
            slider,
            dragged: None,
            marks: Vec::new(),
            marks_for: None,
            _marks: Task::ready(()),
            _subscriptions,
        };
        bar.sync(window, cx);
        bar
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.player.read(cx).state();
        let key = state.current_episode.as_ref().map(|e| e.key());
        let total = state.total_duration.as_secs_f32();
        let fraction = if total > 0.0 {
            (state.current_position.as_secs_f32() / total).clamp(0.0, 1.0)
        } else {
            0.0
        };
        if self.dragged.is_none() {
            self.slider
                .update(cx, |slider, cx| slider.set_value(fraction, window, cx));
        }
        if key != self.marks_for {
            self.marks_for = key;
            self.load_marks(cx);
        }
        cx.notify();
    }

    fn load_marks(&mut self, cx: &mut Context<Self>) {
        self.marks.clear();
        let Some(episode) = self.marks_for else {
            return;
        };
        let http = http(cx);
        let query = NotesQuery {
            episode: Some(episode),
            limit: 200,
            ..Default::default()
        };
        self._marks = load(
            cx,
            async move { http.notes(&query).await },
            move |bar: &mut Self, notes, _| {
                if bar.marks_for == Some(episode) {
                    bar.marks = notes
                        .map(|n| n.notes)
                        .unwrap_or_default()
                        .iter()
                        .filter_map(|n| Some((n.start?, n.end)))
                        .collect();
                }
            },
        );
    }
}

/// Where a mark goes on the bar: start and width, as parts of the whole.
fn placed(start: f64, end: Option<f64>, total: f64) -> Option<(f32, f32)> {
    if total <= 0.0 || start > total {
        return None;
    }
    let end = end.unwrap_or(start).min(total);
    Some(((start / total) as f32, ((end - start) / total) as f32))
}

impl Render for SeekBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.player.read(cx).state();
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        if state.live {
            return h_flex()
                .w_full()
                .justify_center()
                .child(live_badge(cx))
                .into_any_element();
        }
        let total = state.total_duration;
        let position = match self.dragged {
            Some(at) => total.mul_f32(at.clamp(0.0, 1.0)),
            None => state.current_position,
        };
        let warning = theme.warning;
        let marks = self
            .marks
            .iter()
            .filter_map(|(start, end)| placed(*start, *end, total.as_secs_f64()))
            .map(|(left, width)| {
                div()
                    .absolute()
                    .bottom(px(-1.))
                    .left(relative(left))
                    .w(relative(width))
                    .min_w(px(4.))
                    .h(px(3.))
                    .rounded_full()
                    .bg(warning)
            });
        let time = |seconds: u64| {
            div()
                .w(px(56.))
                .flex_shrink_0()
                .text_xs()
                .text_color(muted)
                .child(clock(seconds))
        };
        h_flex()
            .w_full()
            .gap_3()
            .child(time(position.as_secs()).text_right())
            .child(
                div()
                    .relative()
                    .flex_1()
                    .child(Slider::new(&self.slider).accessibility_label(t(cx, "player.seek")))
                    .children(marks),
            )
            .child(time(total.as_secs()))
            .into_any_element()
    }
}

pub fn live_badge(cx: &App) -> impl IntoElement {
    h_flex()
        .gap_1p5()
        .px_2()
        .py_0p5()
        .rounded_full()
        .bg(cx.theme().danger.opacity(0.15))
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().danger)
        .child(div().size(px(6.)).rounded_full().bg(cx.theme().danger))
        .child(t(cx, "player.live"))
}

pub fn speed_label(speed: f32) -> String {
    let text = format!("{speed:.2}");
    format!("{}×", text.trim_end_matches('0').trim_end_matches('.'))
}

pub fn speed_button(id: &'static str, speed: f32, cx: &App) -> impl IntoElement + use<> {
    Button::new(id)
        .label(speed_label(speed))
        .ghost()
        .small()
        .labelled(t(cx, "player.speed"))
        .dropdown_menu(move |menu, _, _| {
            SPEEDS.iter().fold(menu, |menu, &choice| {
                menu.item(
                    PopupMenuItem::new(speed_label(choice))
                        .checked((choice - speed).abs() < 0.01)
                        .on_click(move |_, _, cx| actions::set_speed(choice, cx)),
                )
            })
        })
}

/// Marks this moment. Not for an episode the server doesn't have.
pub fn flag_button(id: &'static str, size: Size, cx: &App) -> Button {
    Button::new(id)
        .icon(Ph::Flag)
        .ghost()
        .with_size(size)
        .labelled(t(cx, "notes.flag"))
        .on_click(|_, window, cx| notes::mark_now(window, cx))
}

fn set_sleep(sleep: Option<Sleep>, cx: &mut App) {
    if let Some(session) = cx.try_global::<Session>() {
        let _ = session.playback().set_sleep(sleep);
    }
}

pub fn sleep_button(
    id: &'static str,
    sleep: Option<Sleep>,
    live: bool,
    size: Size,
    cx: &App,
) -> impl IntoElement + use<> {
    let accent = crate::theme::accent(cx);
    let left: Option<SharedString> = match sleep {
        Some(Sleep::After(left)) => Some(clock(left.as_secs()).into()),
        _ => None,
    };
    Button::new(id)
        .icon(Icon::new(Ph::MoonStars).when(sleep.is_some(), |i| i.text_color(accent)))
        .when_some(left, |b, left| b.label(left).text_color(accent))
        .ghost()
        .with_size(size)
        .labelled(t(cx, "sleep.title"))
        .dropdown_menu(move |menu, _, cx| {
            let menu = SLEEP_MINUTES.iter().fold(menu, |menu, &minutes| {
                menu.item(
                    PopupMenuItem::new(tf(cx, "sleep.minutes", &[("count", &minutes)])).on_click(
                        move |_, _, cx| {
                            set_sleep(Some(Sleep::After(Duration::from_secs(minutes * 60))), cx)
                        },
                    ),
                )
            });
            menu.when(!live, |menu| {
                menu.item(
                    PopupMenuItem::new(t(cx, "sleep.end_of_episode"))
                        .checked(sleep == Some(Sleep::EndOfEpisode))
                        .on_click(|_, _, cx| set_sleep(Some(Sleep::EndOfEpisode), cx)),
                )
            })
            .when(sleep.is_some(), |menu| {
                menu.separator().item(
                    PopupMenuItem::new(t(cx, "sleep.off")).on_click(|_, _, cx| set_sleep(None, cx)),
                )
            })
        })
}

#[cfg(test)]
mod tests {
    use super::{placed, speed_label};

    #[test]
    fn speed_labels() {
        assert_eq!(speed_label(1.0), "1×");
        assert_eq!(speed_label(1.25), "1.25×");
        assert_eq!(speed_label(1.5), "1.5×");
    }

    #[test]
    fn marks_stay_on_the_bar() {
        assert_eq!(placed(50.0, None, 100.0), Some((0.5, 0.0)));
        assert_eq!(placed(50.0, Some(200.0), 100.0), Some((0.5, 0.5)));
        assert_eq!(placed(150.0, None, 100.0), None);
        assert_eq!(placed(1.0, None, 0.0), None);
    }
}
