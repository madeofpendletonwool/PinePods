//! Small movements that make the app feel alive: cards lifting under the pointer, the
//! play button morphing, lists settling in. All of it goes through GPUI's animations,
//! which stand still when "Reduce motion" is on (`cx.reduce_motion()`).

use std::time::Duration;

use gpui_kit::component::Icon;
use gpui_kit::*;

use crate::icons::{Fill, Ph};

/// Springy but settled: a little give, no wobble.
const LIFT_SPRING: SpringConfig = SpringConfig::new(420., 34., 1.);

/// A card that rises a few pixels and casts a shadow under the pointer, and sinks
/// back when pressed.
#[derive(IntoElement)]
pub struct Lift {
    id: ElementId,
    child: AnyElement,
    radius: Pixels,
    /// How far it rises, in pixels.
    height: f32,
}

pub fn lift(id: impl Into<ElementId>, radius: Pixels, child: impl IntoElement) -> Lift {
    Lift {
        id: id.into(),
        child: child.into_any_element(),
        radius,
        height: 3.,
    }
}

impl Lift {
    /// Barely rising, for rows in a list.
    pub fn subtle(mut self) -> Self {
        self.height = 1.;
        self
    }
}

#[derive(Default, Clone, Copy)]
struct Pointer {
    hovered: bool,
    pressed: bool,
}

impl RenderOnce for Lift {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state =
            window.use_keyed_state(ElementId::from((self.id.clone(), "pointer")), cx, |_, _| {
                Pointer::default()
            });
        let pointer = *state.read(cx);
        let target = match (pointer.hovered, pointer.pressed) {
            (_, true) => 0.3,
            (true, false) => 1.0,
            _ => 0.0,
        };
        let set = |state: &Entity<Pointer>, f: fn(&mut Pointer, bool)| {
            let state = state.clone();
            move |value: bool, cx: &mut App| {
                state.update(cx, |p, cx| {
                    f(p, value);
                    cx.notify();
                })
            }
        };
        let hover = set(&state, |p, v| {
            p.hovered = v;
            if !v {
                p.pressed = false;
            }
        });
        let press = set(&state, |p, v| p.pressed = v);
        let release = press.clone();
        let release_out = press.clone();
        let (radius, height) = (self.radius, self.height);
        div()
            .id(self.id.clone())
            .relative()
            .rounded(radius)
            .on_hover(move |hovered, _, cx| hover(*hovered, cx))
            .on_mouse_down(MouseButton::Left, move |_, _, cx| press(true, cx))
            .on_mouse_up(MouseButton::Left, move |_, _, cx| release(false, cx))
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| release_out(false, cx))
            .child(self.child)
            .with_spring(
                ElementId::from((self.id, "lift")),
                SpringAnimation::new(LIFT_SPRING).to(target),
                move |card, v: f32| {
                    let v = v.max(0.0);
                    card.top(px(-height * v)).shadow(vec![BoxShadow {
                        color: black().opacity(0.07 * height * v.min(1.0)),
                        offset: point(px(0.), px(2.5 * height * v)),
                        blur_radius: px(6. * height * v),
                        spread_radius: px(-4.),
                        inset: false,
                    }])
                },
            )
    }
}

/// The play/pause glyph, which pops into its new shape when playback flips.
#[derive(IntoElement)]
pub struct PlayIcon {
    id: ElementId,
    playing: bool,
    size: Pixels,
    color: Hsla,
}

impl PlayIcon {
    pub fn new(id: impl Into<ElementId>, playing: bool, size: Pixels, color: Hsla) -> Self {
        Self {
            id: id.into(),
            playing,
            size,
            color,
        }
    }
}

impl RenderOnce for PlayIcon {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // (what was drawn last, how many times it has flipped)
        let state =
            window.use_keyed_state(ElementId::from((self.id.clone(), "flips")), cx, |_, _| {
                (self.playing, 0usize)
            });
        let (was, mut flips) = *state.read(cx);
        if was != self.playing {
            flips += 1;
            state.update(cx, |s, _| *s = (self.playing, flips));
        }
        let icon = Icon::new(if self.playing {
            Fill(Ph::Pause)
        } else {
            Fill(Ph::Play)
        })
        .size(self.size)
        .text_color(self.color);
        let size = self.size;
        let holder = div()
            .size(size)
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0();
        if flips == 0 {
            return holder.child(icon).into_any_element();
        }
        holder
            .child(icon.with_animation(
                ElementId::from((self.id, SharedString::from(format!("flip-{flips}")))),
                Animation::new(Duration::from_millis(240)).with_easing(ease_out_back),
                move |icon, d| icon.size(size * (0.55 + 0.45 * d)).opacity(d.min(1.0)),
            ))
            .into_any_element()
    }
}

/// Eases out past the end and back, for a little pop.
fn ease_out_back(t: f32) -> f32 {
    let (c1, c3) = (1.70158_f32, 2.70158_f32);
    1. + c3 * (t - 1.).powi(3) + c1 * (t - 1.).powi(2)
}

/// How long the first rows of a fresh list take to settle in, in total.
pub const STAGGER_WINDOW: Duration = Duration::from_millis(700);
/// Rows past this many come in with the last of them.
const STAGGER_ROWS: usize = 12;

/// Row `index` of a list that just loaded, rising into place a beat after the one
/// above it.
pub fn stagger(id: impl Into<ElementId>, index: usize, el: impl IntoElement) -> AnyElement {
    let delay = 0.035 * index.min(STAGGER_ROWS) as f32;
    let duration = 0.26;
    let total = delay + duration;
    div()
        .relative()
        .child(el)
        .with_animation(
            id,
            Animation::new(Duration::from_secs_f32(total)),
            move |row, t| {
                let p = ((t * total - delay) / duration).clamp(0.0, 1.0);
                let p = ease_out_cubic(p);
                row.top(px(10. * (1. - p))).opacity(p)
            },
        )
        .into_any_element()
}

fn ease_out_cubic(t: f32) -> f32 {
    1. - (1. - t).powi(3)
}

#[cfg(test)]
mod tests {
    use super::{ease_out_back, ease_out_cubic};

    #[test]
    fn easings_start_and_end_in_place() {
        for f in [ease_out_back, ease_out_cubic] {
            assert!(f(0.0).abs() < 1e-4);
            assert!((f(1.0) - 1.0).abs() < 1e-4);
        }
        // The pop goes past the end before it settles.
        assert!(ease_out_back(0.7) > 1.0);
    }
}
