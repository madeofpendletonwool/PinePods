//! The windows' views.

pub mod actions;
pub mod episode_row;
pub mod login;
pub mod now_playing;
pub mod pages;
pub mod player;
pub mod player_bar;
pub mod root;
pub mod shell;

use gpui_kit::component::h_flex;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::v_flex;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n::t;

/// Something fetched from the server.
pub enum Loadable<T> {
    Loading,
    Ready(T),
    Failed(SharedString),
}

/// A podcast or episode cover, square, with the default cover while it loads or when
/// there isn't one.
pub fn cover(id: impl Into<ElementId>, url: &str, size: Pixels, cx: &App) -> AnyElement {
    let radius = if size > px(96.) { px(12.) } else { px(6.) };
    let placeholder = move || {
        img("images/default-podcast.png")
            .size_full()
            .object_fit(ObjectFit::Cover)
            .into_any_element()
    };
    let image = if url.trim().is_empty() {
        img("images/default-podcast.png")
    } else {
        img(SharedString::from(url.trim().to_string()))
    };
    div()
        .size(size)
        .flex_shrink_0()
        .rounded(radius)
        .overflow_hidden()
        .bg(cx.theme().muted)
        .child(
            image
                .id(id)
                .size_full()
                .object_fit(ObjectFit::Cover)
                .with_loading(placeholder)
                .with_fallback(placeholder),
        )
        .into_any_element()
}

/// `1:02:03` or `12:34`.
pub fn clock(seconds: u64) -> String {
    let (h, m, s) = (seconds / 3600, (seconds / 60) % 60, seconds % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// `1h 5m`, `45m`, for episode lengths.
pub fn length(seconds: i64, cx: &App) -> Option<SharedString> {
    if seconds <= 0 {
        return None;
    }
    let (h, m) = (seconds / 3600, (seconds / 60) % 60);
    Some(if h > 0 {
        crate::i18n::tf(cx, "time.hours_minutes", &[("hours", &h), ("minutes", &m)])
    } else {
        crate::i18n::tf(cx, "time.minutes", &[("minutes", &m.max(1))])
    })
}

/// A release date from the server (`2024-05-01T10:00:00` and friends) as `May 1, 2024`.
pub fn date(raw: &str) -> String {
    let raw = raw.trim();
    let parsed = chrono::DateTime::parse_from_rfc3339(raw)
        .map(|d| d.naive_local())
        .or_else(|_| chrono::NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S"))
        .or_else(|_| chrono::NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S"));
    match parsed {
        Ok(d) => d.format("%b %-d, %Y").to_string(),
        Err(_) => raw.split('T').next().unwrap_or(raw).to_string(),
    }
}

/// Show-note HTML as plain text, for one-line previews.
pub fn plain_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    let decoded = out
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">");
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The tinted panel behind an episode's or podcast's header: the cover's colour
/// (see `art_colors::wash`) fading down, or a quiet surface without one.
pub fn hero_backdrop(wash: Option<Hsla>, theme: &gpui_kit::component::Theme) -> Div {
    let top = wash.unwrap_or(theme.muted.opacity(0.7));
    div()
        .w_full()
        .p_6()
        .rounded(px(16.))
        .border_1()
        .border_color(theme.border.opacity(0.5))
        .bg(linear_gradient(
            170.,
            linear_color_stop(top, 0.),
            linear_color_stop(top.opacity(0.15), 1.),
        ))
}

/// A page's title row.
pub fn page_header(title: impl Into<SharedString>, cx: &App) -> Div {
    h_flex().w_full().gap_3().pb_4().child(
        div()
            .text_2xl()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().foreground)
            .child(title.into()),
    )
}

/// The middle of a page that's still loading, failed, or has nothing to show.
pub fn loading(cx: &App) -> AnyElement {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_3()
        .child(Spinner::new().large().color(crate::theme::accent(cx)))
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(t(cx, "common.loading")),
        )
        .into_any_element()
}

pub fn failed(message: &SharedString, cx: &App) -> AnyElement {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_2()
        .child(
            gpui_kit::component::Icon::new(crate::icons::Ph::WarningCircle)
                .large()
                .text_color(cx.theme().danger),
        )
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .child(t(cx, "common.load_failed")),
        )
        .child(
            div()
                .text_sm()
                .max_w(px(520.))
                .text_color(cx.theme().muted_foreground)
                .child(message.clone()),
        )
        .into_any_element()
}

pub fn empty(
    icon: crate::icons::Ph,
    title: SharedString,
    body: SharedString,
    cx: &App,
) -> AnyElement {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_2()
        .child(
            div().p_4().rounded_full().bg(cx.theme().muted).child(
                gpui_kit::component::Icon::new(icon)
                    .size(px(32.))
                    .text_color(cx.theme().muted_foreground),
            ),
        )
        .child(
            div()
                .pt_2()
                .text_lg()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            div()
                .text_sm()
                .max_w(px(420.))
                .text_center()
                .text_color(cx.theme().muted_foreground)
                .child(body),
        )
        .into_any_element()
}

/// A row of choices, one selected, like tabs: on a muted track, the selected one raised.
pub fn segmented(
    id: impl Into<ElementId>,
    labels: Vec<SharedString>,
    selected: usize,
    on_select: impl Fn(&usize, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let on_select = std::rc::Rc::new(on_select);
    h_flex()
        .id(id.into())
        .p_1()
        .gap_1()
        .rounded(theme.radius_lg)
        .bg(theme.muted)
        .children(labels.into_iter().enumerate().map(|(i, label)| {
            let active = i == selected;
            let on_select = on_select.clone();
            div()
                .id(i)
                .px_3()
                .py_1()
                .rounded(theme.radius)
                .text_sm()
                .cursor_pointer()
                .when(active, |d| {
                    d.bg(theme.background)
                        .shadow_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                })
                .when(!active, |d| {
                    d.text_color(theme.muted_foreground)
                        .hover(|d| d.text_color(theme.foreground))
                })
                .on_click(move |_, window, cx| on_select(&i, window, cx))
                .child(label)
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{clock, date, plain_text};

    #[test]
    fn clocks() {
        assert_eq!(clock(65), "1:05");
        assert_eq!(clock(3723), "1:02:03");
    }

    #[test]
    fn dates() {
        assert_eq!(date("2024-05-01T10:00:00"), "May 1, 2024");
        assert_eq!(date("2024-05-01 10:00:00"), "May 1, 2024");
        assert_eq!(date("garbage"), "garbage");
    }

    #[test]
    fn strips_html() {
        assert_eq!(plain_text("<p>Hi &amp; <b>bye</b></p>"), "Hi & bye");
    }
}
