//! Private addresses the server may fetch feeds, audio and artwork from.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::TrustedNetwork;

use super::{group, load, note, notify_error, row, send};
use crate::i18n::t;
use crate::icons::Ph;
use crate::ui::Labelled as _;
use crate::ui::request::http;

pub struct TrustedNetworks {
    /// `None` on servers without the setting.
    entries: Option<Vec<TrustedNetwork>>,
    value: Entity<InputState>,
    label: Entity<InputState>,
    problem: Option<SharedString>,
    _load: Task<()>,
    _enter: Vec<Subscription>,
}

impl TrustedNetworks {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let value = cx.new(|cx| InputState::new(window, cx).placeholder("192.168.1.0/24"));
        let label = cx.new(|cx| InputState::new(window, cx).placeholder(t(cx, "networks.label")));
        let _enter = [&value, &label]
            .map(|input| {
                cx.subscribe_in(input, window, |view: &mut Self, _, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        view.add(window, cx);
                    }
                })
            })
            .into();
        let mut view = Self {
            entries: None,
            value,
            label,
            problem: None,
            _load: Task::ready(()),
            _enter,
        };
        view.reload(cx);
        view
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let http = http(cx);
        self._load = load(
            cx,
            async move { http.trusted_networks().await },
            |view: &mut Self, result, _| view.entries = result.ok(),
        );
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.value.read(cx).value().trim().to_string();
        let label = self.label.read(cx).value().trim().to_string();
        if value.is_empty() {
            return;
        }
        let http = http(cx);
        send(
            window,
            cx,
            async move { http.trust_network(&value, &label).await },
            |view: &mut Self, result, window, cx| match result {
                Ok(None) => {
                    view.problem = None;
                    for input in [&view.value, &view.label] {
                        input.update(cx, |input, cx| input.set_value("", window, cx));
                    }
                    view.reload(cx);
                }
                Ok(Some(problem)) => view.problem = Some(problem.into()),
                Err(problem) => view.problem = Some(problem),
            },
        );
    }

    fn remove(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let http = http(cx);
        send(
            window,
            cx,
            async move { http.distrust_network(id).await },
            |view: &mut Self, result, window, cx| {
                if let Err(e) = result {
                    notify_error(e, window, cx);
                }
                view.reload(cx);
            },
        );
    }
}

impl Render for TrustedNetworks {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(entries) = &self.entries else {
            return div().into_any_element();
        };
        let danger = cx.theme().danger;
        group(t(cx, "networks.title"), cx)
            .child(note(t(cx, "networks.body"), cx))
            .children(entries.iter().map(|entry| {
                let id = entry.id;
                row(
                    entry.value.clone().into(),
                    entry
                        .label
                        .clone()
                        .filter(|l| !l.is_empty())
                        .map(SharedString::from),
                    Button::new(("remove-network", id as u64))
                        .icon(Ph::Trash)
                        .ghost()
                        .small()
                        .labelled(t(cx, "networks.remove"))
                        .on_click(
                            cx.listener(move |view, _, window, cx| view.remove(id, window, cx)),
                        ),
                    cx,
                )
            }))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.value)))
                    .child(div().flex_1().child(Input::new(&self.label)))
                    .child(
                        Button::new("add-network")
                            .label(t(cx, "networks.add"))
                            .outline()
                            .on_click(cx.listener(|view, _, window, cx| view.add(window, cx))),
                    ),
            )
            .when_some(self.problem.clone(), |col, problem| {
                col.child(div().text_sm().text_color(danger).child(problem))
            })
            .into_any_element()
    }
}
