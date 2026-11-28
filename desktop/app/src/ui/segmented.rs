//! A row of choices, one selected, like tabs: on a muted track, with the raised
//! selection sliding to whichever is picked.

use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::h_flex;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

const SLIDE: Duration = Duration::from_millis(280);
/// The track's padding around the choices.
const PAD: Pixels = px(4.);

type OnSelect = Rc<dyn Fn(&usize, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Segmented {
    id: ElementId,
    labels: Vec<SharedString>,
    selected: usize,
    on_select: OnSelect,
}

impl Segmented {
    pub fn new(
        id: impl Into<ElementId>,
        labels: Vec<SharedString>,
        selected: usize,
        on_select: impl Fn(&usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            labels,
            selected,
            on_select: Rc::new(on_select),
        }
    }
}

/// Where each choice sits on the track, measured from the last frame drawn, and
/// where the selection was before it moved.
#[derive(Default)]
struct Slots {
    choices: Vec<Bounds<Pixels>>,
    shown: Option<usize>,
    from: Option<Bounds<Pixels>>,
}

impl RenderOnce for Segmented {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let slots =
            window.use_keyed_state(ElementId::from((self.id.clone(), "slots")), cx, |_, _| {
                Slots::default()
            });
        let selected = self.selected;
        slots.update(cx, |s, _| {
            if s.shown != Some(selected) {
                s.from = s.shown.and_then(|i| s.choices.get(i).copied());
                s.shown = Some(selected);
            }
        });
        let (to, from) = {
            let s = slots.read(cx);
            (s.choices.get(selected).copied(), s.from)
        };
        let pill = to.map(|to| {
            let from = from.unwrap_or(to);
            div()
                .absolute()
                .top(to.origin.y)
                .h(to.size.height)
                .left(from.origin.x)
                .w(from.size.width)
                .rounded(theme.radius)
                .bg(theme.background)
                .shadow_xs()
                .with_animation(
                    ElementId::from((
                        self.id.clone(),
                        SharedString::from(format!("pill-{selected}")),
                    )),
                    Animation::new(SLIDE).with_easing(ease_out_quint()),
                    move |pill, d| {
                        let lerp = |a: Pixels, b: Pixels| a + (b - a) * d;
                        pill.left(lerp(from.origin.x, to.origin.x))
                            .w(lerp(from.size.width, to.size.width))
                    },
                )
        });
        let measured = to.is_some();
        let count = self.labels.len();
        let on_select = self.on_select.clone();
        h_flex()
            .relative()
            .p(PAD)
            .gap_1()
            .rounded(theme.radius_lg)
            .bg(theme.muted)
            .children(pill)
            .children(self.labels.into_iter().enumerate().map(|(i, label)| {
                let active = i == selected;
                let on_select = on_select.clone();
                div()
                    .id(i)
                    .px_3()
                    .py_1()
                    .rounded(theme.radius)
                    .text_sm()
                    .cursor_pointer()
                    // Until the choices are measured, the selection is drawn in place.
                    .when(active && !measured, |d| d.bg(theme.background).shadow_xs())
                    .when(active, |d| {
                        d.font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                    })
                    .when(!active, |d| {
                        d.text_color(theme.muted_foreground)
                            .hover(|d| d.text_color(theme.foreground))
                    })
                    .on_click(move |_, window, cx| on_select(&i, window, cx))
                    .child(label)
            }))
            .on_children_prepainted(move |bounds, _, cx| {
                // The choices are the last `count` children; the track starts `PAD`
                // before the first of them.
                let choices = &bounds[bounds.len().saturating_sub(count)..];
                let Some(first) = choices.first() else {
                    return;
                };
                let origin = first.origin - point(PAD, PAD);
                let relative: Vec<Bounds<Pixels>> = choices
                    .iter()
                    .map(|b| Bounds::new(b.origin - origin, b.size))
                    .collect();
                slots.update(cx, |s, cx| {
                    if s.choices != relative {
                        s.choices = relative;
                        cx.notify();
                    }
                });
            })
            .id(self.id)
    }
}
