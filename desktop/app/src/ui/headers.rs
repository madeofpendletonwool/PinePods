//! The list of custom request headers an access proxy wants, on the sign-in screen and
//! in Settings. A saved value is never shown again.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::net::{CustomHeader, HeaderProblem, check_name, check_value};

use crate::i18n::t;
use crate::icons::Ph;
use crate::ui::Labelled as _;

pub struct HeadersChanged;

impl EventEmitter<HeadersChanged> for HeaderEditor {}

pub struct HeaderEditor {
    headers: Vec<CustomHeader>,
    name: Entity<InputState>,
    value: Entity<InputState>,
    problem: Option<&'static str>,
    _subscriptions: Vec<Subscription>,
}

impl HeaderEditor {
    pub fn new(headers: Vec<CustomHeader>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name =
            cx.new(|cx| InputState::new(window, cx).placeholder(t(cx, "connection.header_name")));
        let value = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t(cx, "connection.header_value"))
                .masked(true)
        });
        let _subscriptions = [&name, &value]
            .map(|input| {
                cx.subscribe_in(input, window, |view: &mut Self, _, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        view.add(window, cx);
                    }
                })
            })
            .into();
        Self {
            headers,
            name,
            value,
            problem: None,
            _subscriptions,
        }
    }

    pub fn headers(&self) -> &[CustomHeader] {
        &self.headers
    }

    /// Adds what's typed, so it isn't lost by signing in without pressing Add. False
    /// when it can't be used.
    pub fn take_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let empty = self.name.read(cx).value().trim().is_empty()
            && self.value.read(cx).value().trim().is_empty();
        empty || self.add(window, cx)
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let name = self.name.read(cx).value().trim().to_string();
        let value = self.value.read(cx).value().trim().to_string();
        self.problem = check_name(&name)
            .and_then(|()| check_value(&value))
            .err()
            .map(problem_key);
        cx.notify();
        if self.problem.is_some() {
            return false;
        }
        self.headers.retain(|h| !h.name.eq_ignore_ascii_case(&name));
        self.headers.push(CustomHeader { name, value });
        for input in [&self.name, &self.value] {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        cx.emit(HeadersChanged);
        true
    }
}

fn problem_key(problem: HeaderProblem) -> &'static str {
    match problem {
        HeaderProblem::EmptyName => "connection.header_empty_name",
        HeaderProblem::InvalidName => "connection.header_invalid_name",
        HeaderProblem::ReservedName => "connection.header_reserved",
        HeaderProblem::EmptyValue => "connection.header_empty_value",
        HeaderProblem::InvalidValue => "connection.header_invalid_value",
        HeaderProblem::TooLong => "connection.header_too_long",
    }
}

impl Render for HeaderEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        v_flex()
            .gap_2()
            .children(self.headers.iter().enumerate().map(|(i, header)| {
                h_flex()
                    .gap_2()
                    .pl_3()
                    .pr_1()
                    .py_1()
                    .rounded(theme.radius)
                    .bg(theme.muted)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .child(header.name.clone()),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child("••••••••"),
                    )
                    .child(
                        Button::new(("remove-header", i))
                            .icon(Ph::X)
                            .ghost()
                            .xsmall()
                            .labelled(t(cx, "connection.header_remove"))
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.headers.remove(i);
                                cx.emit(HeadersChanged);
                                cx.notify();
                            })),
                    )
            }))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.name).small()))
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.value).small().mask_toggle()),
                    )
                    .child(
                        Button::new("add-header")
                            .label(t(cx, "connection.header_add"))
                            .small()
                            .outline()
                            .on_click(cx.listener(|view, _, window, cx| {
                                view.add(window, cx);
                            })),
                    ),
            )
            .when_some(self.problem, |col, key| {
                col.child(div().text_xs().text_color(theme.danger).child(t(cx, key)))
            })
    }
}
