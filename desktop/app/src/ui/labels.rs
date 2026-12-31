//! Labels: the user's own coloured tags for episodes, kept in one place so every list
//! can show them.

use std::collections::HashMap;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use pinepods_core::api::EpisodeKey;
use pinepods_core::api::library::Label;

use crate::i18n::t;
use crate::icons::Ph;
use crate::ui::Labelled as _;
use crate::ui::request::{ask, http, notify_error, send};

#[derive(Default)]
pub struct Labels {
    pub all: Vec<Label>,
    given: HashMap<EpisodeKey, Vec<i64>>,
}

impl Global for Labels {}

impl Labels {
    pub fn of(&self, episode: EpisodeKey) -> impl Iterator<Item = &Label> {
        let ids = self.given.get(&episode).map(Vec::as_slice).unwrap_or(&[]);
        self.all.iter().filter(|l| ids.contains(&l.label_id))
    }

    fn assign(&mut self, episodes: &[EpisodeKey], label: i64, on: bool) {
        for key in episodes {
            let ids = self.given.entry(*key).or_default();
            ids.retain(|id| *id != label);
            if on {
                ids.push(label);
            }
        }
    }
}

/// Fetches the labels and which episodes carry them. A server without labels
/// leaves them empty.
pub fn load(cx: &mut App) {
    cx.set_global(Labels::default());
    if crate::offline::is_offline(cx) {
        return;
    }
    let http = http(cx);
    let request = crate::runtime::spawn(async move {
        let all = http.labels().await?;
        let given = http.label_assignments().await?;
        Ok::<_, pinepods_core::api::ApiError>((all, given))
    });
    cx.spawn(async move |cx| {
        if let Ok(Ok((all, assignments))) = request.await {
            let mut given: HashMap<EpisodeKey, Vec<i64>> = HashMap::new();
            for a in assignments {
                given
                    .entry(EpisodeKey {
                        episode_id: a.episode_id,
                        is_youtube: a.is_youtube,
                    })
                    .or_default()
                    .push(a.label_id);
            }
            cx.update(|cx| {
                cx.set_global(Labels { all, given });
                cx.refresh_windows();
            });
        }
    })
    .detach();
}

/// `#rrggbb` as a colour, with a quiet grey for anything else.
pub fn color(label: &Label) -> Hsla {
    COLORS
        .iter()
        .find(|(name, _)| *name == label.color)
        .map_or(hsla(0., 0., 0.5, 1.), |(_, hex)| rgb(*hex).into())
}

/// The coloured chips of an episode's labels.
pub fn chips(episode: EpisodeKey, cx: &App) -> Vec<AnyElement> {
    let Some(labels) = cx.try_global::<Labels>() else {
        return Vec::new();
    };
    labels
        .of(episode)
        .take(4)
        .map(|label| {
            let color = color(label);
            h_flex()
                .flex_shrink_0()
                .gap_1()
                .px_1p5()
                .rounded_full()
                .bg(color.opacity(0.18))
                .text_xs()
                .text_color(cx.theme().foreground)
                .child(div().size(px(6.)).rounded_full().bg(color))
                .child(div().max_w(px(120.)).truncate().child(label.name.clone()))
                .into_any_element()
        })
        .collect()
}

/// Opens the dialog that puts labels on `episodes`.
pub fn pick(episodes: Vec<EpisodeKey>, window: &mut Window, cx: &mut App) {
    let picker = cx.new(|cx| Picker::new(episodes, window, cx));
    window.open_dialog(cx, move |dialog, _, cx| {
        dialog
            .title(t(cx, "labels.title"))
            .w(px(420.))
            .child(picker.clone())
    });
}

struct Picker {
    episodes: Vec<EpisodeKey>,
    name: Entity<InputState>,
    busy: bool,
    _subscription: Subscription,
}

impl Picker {
    fn new(episodes: Vec<EpisodeKey>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name =
            cx.new(|cx| InputState::new(window, cx).placeholder(t(cx, "labels.new_placeholder")));
        let _subscription = cx.subscribe_in(&name, window, |picker, _, event, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                picker.create(window, cx);
            }
        });
        Self {
            episodes,
            name,
            busy: false,
            _subscription,
        }
    }

    fn toggle(&mut self, label: i64, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let episodes = self.episodes.clone();
        cx.global_mut::<Labels>().assign(&episodes, label, on);
        cx.refresh_windows();
        let http = http(cx);
        let sent = episodes.clone();
        send(
            window,
            cx,
            async move { http.assign_label(label, &sent, on).await },
            move |_, result, window, cx| {
                if let Err(e) = result {
                    cx.global_mut::<Labels>().assign(&episodes, label, !on);
                    notify_error(e, window, cx);
                }
            },
        );
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_string();
        if name.is_empty() || self.busy {
            return;
        }
        self.busy = true;
        let http = http(cx);
        send(
            window,
            cx,
            async move { http.create_label(&name, None).await },
            |picker, result, window, cx| {
                picker.busy = false;
                match result {
                    Ok(label) => {
                        let id = label.label_id;
                        cx.global_mut::<Labels>().all.push(label);
                        picker
                            .name
                            .update(cx, |input, cx| input.set_value("", window, cx));
                        if picker.episodes.is_empty() {
                            window.close_dialog(cx);
                        } else {
                            picker.toggle(id, true, window, cx);
                        }
                    }
                    Err(e) => notify_error(e, window, cx),
                }
            },
        );
    }
}

impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let labels = cx.try_global::<Labels>();
        let rows: Vec<(i64, SharedString, Hsla, usize)> = labels
            .map(|store| {
                store
                    .all
                    .iter()
                    .map(|l| {
                        let on = self
                            .episodes
                            .iter()
                            .filter(|e| store.of(**e).any(|x| x.label_id == l.label_id))
                            .count();
                        (l.label_id, l.name.clone().into(), color(l), on)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let total = self.episodes.len();
        let muted = cx.theme().muted_foreground;
        v_flex()
            .gap_3()
            .child(if rows.is_empty() {
                div()
                    .py_2()
                    .text_sm()
                    .text_color(muted)
                    .child(t(cx, "labels.none"))
                    .into_any_element()
            } else {
                v_flex()
                    .id("label-choices")
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .gap_2()
                    .children(rows.into_iter().map(|(id, name, color, on)| {
                        h_flex()
                            .gap_3()
                            .px_1()
                            .child(
                                Checkbox::new(("label", id as u64))
                                    .checked(on > 0 && on == total)
                                    .indeterminate(on > 0 && on < total)
                                    .label(name)
                                    .on_click(cx.listener(move |picker, on: &bool, window, cx| {
                                        picker.toggle(id, *on, window, cx)
                                    })),
                            )
                            .child(div().flex_1())
                            .child(div().size(px(10.)).rounded_full().bg(color))
                    }))
                    .into_any_element()
            })
            .child(
                h_flex()
                    .gap_2()
                    .pt_3()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(div().flex_1().child(Input::new(&self.name).small()))
                    .child(
                        Button::new("create-label")
                            .icon(Ph::Plus)
                            .label(t(cx, "labels.create"))
                            .small()
                            .outline()
                            .loading(self.busy)
                            .on_click(cx.listener(|p, _, window, cx| p.create(window, cx))),
                    ),
            )
            .child(
                h_flex().justify_end().child(
                    Button::new("labels-done")
                        .label(t(cx, "podcast_settings.done"))
                        .primary()
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
    }
}

/// The colours the server knows, by name.
const COLORS: &[(&str, u32)] = &[
    ("blue", 0x3b82f6),
    ("green", 0x22c55e),
    ("yellow", 0xeab308),
    ("orange", 0xf97316),
    ("red", 0xef4444),
    ("purple", 0x8b5cf6),
    ("pink", 0xec4899),
    ("teal", 0x14b8a6),
    ("gray", 0x64748b),
];

/// The labels in Settings: rename, recolour, delete.
pub struct ManageLabels {
    editing: Option<(i64, Entity<InputState>)>,
}

impl ManageLabels {
    pub fn new(cx: &mut Context<Self>) -> Self {
        load(cx);
        cx.observe_global::<Labels>(|_, cx| cx.notify()).detach();
        Self { editing: None }
    }

    fn save(&mut self, label: Label, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        let http = http(cx);
        let sent = label.clone();
        ask(
            window,
            cx,
            async move {
                http.update_label(sent.label_id, &sent.name, &sent.color)
                    .await
            },
            move |(), _, cx| {
                let store = cx.global_mut::<Labels>();
                if let Some(l) = store.all.iter_mut().find(|l| l.label_id == label.label_id) {
                    *l = label;
                }
                cx.refresh_windows();
            },
        );
        cx.notify();
    }

    fn row(&self, label: &Label, cx: &mut Context<Self>) -> AnyElement {
        let id = label.label_id;
        let editing = self
            .editing
            .as_ref()
            .filter(|(e, _)| *e == id)
            .map(|(_, input)| input.clone());
        let theme = cx.theme().clone();
        let swatches = editing.is_some().then(|| {
            h_flex().gap_2().children(COLORS.iter().map(|&(name, hex)| {
                let mut next = label.clone();
                next.color = name.to_string();
                let ring = if label.color == name {
                    theme.foreground
                } else {
                    transparent_black()
                };
                div()
                    .id(SharedString::from(format!("swatch-{id}-{name}")))
                    .size(px(20.))
                    .rounded_full()
                    .border_2()
                    .border_color(ring)
                    .bg(rgb(hex))
                    .cursor_pointer()
                    .tab_index(0)
                    .role(Role::Button)
                    .aria_label(name)
                    .on_click(
                        cx.listener(move |view, _, window, cx| view.save(next.clone(), window, cx)),
                    )
            }))
        });
        let target = label.clone();
        v_flex()
            .gap_3()
            .px_4()
            .py_3()
            .rounded(theme.radius_lg)
            .bg(theme.muted)
            .child(
                h_flex()
                    .gap_3()
                    .child(div().size(px(12.)).rounded_full().bg(color(label)))
                    .child(match &editing {
                        Some(input) => div()
                            .flex_1()
                            .child(Input::new(input).small())
                            .into_any_element(),
                        None => v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(label.name.clone()))
                            .child(div().text_xs().text_color(theme.muted_foreground).child(
                                crate::i18n::tn(cx, "common.episode_count", label.episode_count),
                            ))
                            .into_any_element(),
                    })
                    .child(match editing {
                        Some(input) => Button::new(("save-label", id as u64))
                            .label(t(cx, "account.save"))
                            .small()
                            .primary()
                            .on_click(cx.listener(move |view, _, window, cx| {
                                let mut next = target.clone();
                                let name = input.read(cx).value().trim().to_string();
                                if !name.is_empty() {
                                    next.name = name;
                                }
                                view.save(next, window, cx)
                            })),
                        None => Button::new(("edit-label", id as u64))
                            .icon(Ph::PencilSimple)
                            .ghost()
                            .small()
                            .labelled(t(cx, "labels.rename"))
                            .on_click(cx.listener(move |view, _, window, cx| {
                                let name = target.name.clone();
                                let input =
                                    cx.new(|cx| InputState::new(window, cx).default_value(name));
                                view.editing = Some((id, input));
                                cx.notify();
                            })),
                    })
                    .child(
                        Button::new(("delete-label", id as u64))
                            .icon(Ph::Trash)
                            .ghost()
                            .small()
                            .labelled(t(cx, "labels.delete"))
                            .on_click(move |_, window, cx| {
                                let http = http(cx);
                                ask(
                                    window,
                                    cx,
                                    async move { http.delete_label(id).await },
                                    move |(), _, cx| {
                                        cx.global_mut::<Labels>().all.retain(|l| l.label_id != id);
                                        cx.refresh_windows();
                                    },
                                );
                            }),
                    ),
            )
            .children(swatches)
            .into_any_element()
    }
}

impl Render for ManageLabels {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let labels = cx.global::<Labels>().all.clone();
        let rows: Vec<AnyElement> = labels.iter().map(|l| self.row(l, cx)).collect();
        v_flex().gap_2().children(rows).child(
            h_flex().pt_1().child(
                Button::new("new-label")
                    .icon(Ph::Plus)
                    .label(t(cx, "labels.create"))
                    .small()
                    .outline()
                    .on_click(|_, window, cx| pick(Vec::new(), window, cx)),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{EpisodeKey, Label, Labels};

    fn key(episode_id: i64) -> EpisodeKey {
        EpisodeKey {
            episode_id,
            is_youtube: false,
        }
    }

    #[test]
    fn labels_go_on_and_come_off() {
        let label = |label_id| Label {
            label_id,
            name: String::new(),
            color: String::new(),
            episode_count: 0,
        };
        let mut labels = Labels {
            all: vec![label(1), label(2)],
            ..Default::default()
        };
        labels.assign(&[key(5), key(6)], 2, true);
        labels.assign(&[key(5)], 2, true);
        assert_eq!(labels.of(key(5)).count(), 1);
        labels.assign(&[key(5)], 2, false);
        assert_eq!(labels.of(key(5)).count(), 0);
        assert_eq!(labels.of(key(6)).count(), 1);
    }
}
