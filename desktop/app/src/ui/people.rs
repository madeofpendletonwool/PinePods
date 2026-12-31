//! People credited on podcasts and episodes, as a row of faces that open their page.

use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::*;
use pinepods_core::api::CreditedPerson;

use crate::i18n::t;
use crate::icons::Ph;
use crate::ui::shell::{self, Route};

/// A round photo, or a person icon when there isn't one.
pub fn avatar(id: impl Into<ElementId>, url: Option<&str>, size: Pixels, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let placeholder = move || {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(Icon::new(Ph::User).text_color(muted))
            .into_any_element()
    };
    let photo = url.map(str::trim).filter(|u| !u.is_empty()).map(|url| {
        img(SharedString::from(url.to_string()))
            .id(id)
            .size_full()
            .rounded_full()
            .object_fit(ObjectFit::Cover)
            .with_loading(placeholder)
            .with_fallback(placeholder)
            .into_any_element()
    });
    div()
        .size(size)
        .flex_shrink_0()
        .rounded_full()
        .overflow_hidden()
        .bg(cx.theme().muted)
        .child(photo.unwrap_or_else(placeholder))
        .into_any_element()
}

/// What someone did here, in words: Host, Guest, …
pub fn role_label(role: &str, cx: &App) -> SharedString {
    match role {
        "host" => t(cx, "people.host"),
        "co-host" => t(cx, "people.co_host"),
        "guest" => t(cx, "people.guest"),
        "" => SharedString::default(),
        other => {
            let mut chars = other.chars();
            chars
                .next()
                .map(|c| c.to_uppercase().chain(chars).collect::<String>())
                .unwrap_or_default()
                .into()
        }
    }
}

/// Faces and names in a wrapping row. Empty when there's no one.
pub fn people_row(
    id: &'static str,
    people: &[CreditedPerson],
    limit: usize,
    cx: &App,
) -> Option<AnyElement> {
    if people.is_empty() {
        return None;
    }
    let theme = cx.theme();
    Some(
        h_flex()
            .flex_wrap()
            .gap_2()
            .children(people.iter().take(limit).map(|person| {
                let person_id = person.id;
                h_flex()
                    .id((id, person.id as u64))
                    .gap_2()
                    .pl_1()
                    .pr_3()
                    .py_1()
                    .rounded_full()
                    .bg(theme.secondary)
                    .cursor_pointer()
                    .hover(|chip| chip.bg(theme.secondary_hover))
                    .on_click(move |_, window, cx| shell::go(Route::Person(person_id), window, cx))
                    .child(avatar(
                        ElementId::Name(format!("{id}-face-{}", person.id).into()),
                        person.img.as_deref(),
                        px(28.),
                        cx,
                    ))
                    .child(
                        v_flex()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(person.name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(role_label(&person.role, cx)),
                            ),
                    )
            }))
            .into_any_element(),
    )
}
