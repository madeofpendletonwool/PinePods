//! A dialog of labelled fields with a save button, for short forms.

use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n::t;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Line,
    Secret,
    Text,
}

/// One field: what it's called, what it starts with, and a line of help.
pub struct Field {
    label: SharedString,
    help: Option<SharedString>,
    value: String,
    kind: Kind,
}

impl Field {
    pub fn new(label: SharedString, value: impl Into<String>) -> Self {
        Self {
            label,
            help: None,
            value: value.into(),
            kind: Kind::Line,
        }
    }

    pub fn help(mut self, help: SharedString) -> Self {
        self.help = Some(help);
        self
    }

    pub fn secret(mut self) -> Self {
        self.kind = Kind::Secret;
        self
    }

    /// Room for several lines.
    pub fn text(mut self) -> Self {
        self.kind = Kind::Text;
        self
    }
}

enum Entry {
    Line(Entity<InputState>),
    Text(Entity<TextareaState>),
}

impl Entry {
    fn value(&self, cx: &App) -> String {
        match self {
            Entry::Line(input) => input.read(cx).value().trim().to_string(),
            Entry::Text(input) => input.read(cx).value().trim().to_string(),
        }
    }
}

type OnSave = Rc<dyn Fn(Vec<String>, &mut Window, &mut App)>;
/// Another button, which closes the form too.
pub type Extra = (SharedString, Rc<dyn Fn(&mut Window, &mut App)>);

struct Form {
    fields: Vec<(SharedString, Option<SharedString>, Entry)>,
    note: Option<SharedString>,
    extra: Option<Extra>,
    on_save: OnSave,
}

/// Opens the form; `on_save` gets the fields' values in order, after it closes.
pub fn open(
    title: SharedString,
    note: Option<SharedString>,
    fields: Vec<Field>,
    extra: Option<Extra>,
    window: &mut Window,
    cx: &mut App,
    on_save: impl Fn(Vec<String>, &mut Window, &mut App) + 'static,
) {
    let fields = fields
        .into_iter()
        .map(|field| {
            let entry = if field.kind == Kind::Text {
                Entry::Text(cx.new(|cx| {
                    TextareaState::new(window, cx)
                        .auto_grow(4, 10)
                        .default_value(field.value)
                }))
            } else {
                Entry::Line(cx.new(|cx| {
                    InputState::new(window, cx)
                        .masked(field.kind == Kind::Secret)
                        .default_value(field.value)
                }))
            };
            (field.label, field.help, entry)
        })
        .collect();
    let form = cx.new(|_| Form {
        fields,
        note,
        extra,
        on_save: Rc::new(on_save),
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title(title.clone()).w(px(540.)).child(form.clone())
    });
}

impl Form {
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let values = self.fields.iter().map(|(_, _, e)| e.value(cx)).collect();
        window.close_dialog(cx);
        (self.on_save.clone())(values, window, cx);
    }
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let small = |text: SharedString| div().text_xs().text_color(muted).child(text);
        v_flex()
            .gap_3()
            .when_some(self.note.clone(), |col, note| {
                col.child(div().text_sm().text_color(muted).child(note))
            })
            .child(
                v_flex()
                    .id("form-fields")
                    .max_h(px(480.))
                    .overflow_y_scroll()
                    .gap_3()
                    .children(self.fields.iter().map(|(label, help, entry)| {
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(label.clone()),
                            )
                            .child(match entry {
                                Entry::Line(input) => Input::new(input).into_any_element(),
                                Entry::Text(input) => Textarea::new(input).into_any_element(),
                            })
                            .when_some(help.clone(), |col, help| col.child(small(help)))
                    })),
            )
            .child(
                h_flex()
                    .gap_2()
                    .when_some(self.extra.clone(), |row, (label, run)| {
                        row.child(Button::new("form-extra").label(label).ghost().on_click(
                            move |_, window, cx| {
                                window.close_dialog(cx);
                                run(window, cx)
                            },
                        ))
                    })
                    .child(div().flex_1())
                    .child(
                        Button::new("form-cancel")
                            .label(t(cx, "common.cancel"))
                            .ghost()
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("form-save")
                            .label(t(cx, "common.save"))
                            .primary()
                            .on_click(cx.listener(|form, _, window, cx| form.save(window, cx))),
                    ),
            )
    }
}
