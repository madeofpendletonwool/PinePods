//! The windows' views.

pub mod actions;
pub mod activity;
pub mod add_link;
pub mod collections;
pub mod complete;
pub mod controls;
pub mod cover;
pub mod devices;
pub mod episode_edit;
pub mod episode_row;
pub mod form;
pub mod grid;
pub mod headers;
pub mod labels;
pub mod local_podcast;
pub mod login;
pub mod motion;
pub mod notes;
pub mod now_playing;
pub mod pages;
pub mod people;
pub mod player;
pub mod player_bar;
pub mod playlist_edit;
pub mod podcast_menu;
pub mod podcast_settings;
pub mod request;
pub mod rewind;
pub mod root;
pub mod segmented;
pub mod share;
pub mod shell;
pub mod sidebar;
pub mod skeleton;
pub mod transcript;
pub mod video;

use std::sync::atomic::{AtomicUsize, Ordering};

use gpui_kit::component::h_flex;
use gpui_kit::component::v_flex;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use pinepods_core::api::EpisodeKey;

use crate::i18n::t;

/// A number for an episode's elements. Videos and podcast episodes can share an id.
pub fn episode_ui_id(key: EpisodeKey) -> u64 {
    (key.episode_id as u64) << 1 | u64::from(key.is_youtube)
}

/// An icon-only button's name: shown as its tooltip and read out by screen readers.
pub trait Labelled {
    fn labelled(self, label: impl Into<SharedString>) -> Self;
}

impl Labelled for gpui_kit::component::button::Button {
    fn labelled(self, label: impl Into<SharedString>) -> Self {
        let label = label.into();
        self.accessibility_label(label.clone()).tooltip(label)
    }
}

/// Something fetched from the server.
pub enum Loadable<T> {
    Loading,
    Ready(T),
    Failed(SharedString),
}

/// A podcast or episode cover, square, with the default cover while it loads or when
/// there isn't one.
pub fn cover(id: impl Into<ElementId>, url: &str, size: Pixels, _cx: &App) -> AnyElement {
    let radius = if size > px(96.) { px(12.) } else { px(6.) };
    cover::Cover::new(id, url, Some(size), radius).into_any_element()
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
    let (key, h, m) = length_parts(seconds)?;
    Some(crate::i18n::tf(cx, key, &[("hours", &h), ("minutes", &m)]))
}

/// The string for a length and its hours and minutes: `2h`, not `2h 0m`.
fn length_parts(seconds: i64) -> Option<(&'static str, i64, i64)> {
    if seconds <= 0 {
        return None;
    }
    let (h, m) = (seconds / 3600, (seconds / 60) % 60);
    Some(match (h, m) {
        (0, m) => ("time.minutes", 0, m.max(1)),
        (h, 0) => ("time.hours", h, 0),
        (h, m) => ("time.hours_minutes", h, m),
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
        Ok(d) => day(d.date()),
        Err(_) => raw.split('T').next().unwrap_or(raw).to_string(),
    }
}

/// A day the way the account writes dates.
pub fn day(day: chrono::NaiveDate) -> String {
    match DATE_FORMAT.load(Ordering::Relaxed) {
        0 => crate::i18n::friendly_date(day),
        chosen => day.format(DATE_FORMATS[chosen].1).to_string(),
    }
}

/// The account's date formats by the server's names. The first is what new accounts
/// have, so it stands for no choice and gets the friendlier form.
pub const DATE_FORMATS: [(&str, &str); 6] = [
    ("ISO", "%b %-d, %Y"),
    ("YMD", "%Y-%m-%d"),
    ("MDY", "%m-%d-%Y"),
    ("DMY", "%d-%m-%Y"),
    ("USA", "%m/%d/%Y"),
    ("EUR", "%d.%m.%Y"),
];

static DATE_FORMAT: AtomicUsize = AtomicUsize::new(0);

pub fn set_date_format(name: &str) {
    let index = DATE_FORMATS.iter().position(|(n, _)| *n == name);
    DATE_FORMAT.store(index.unwrap_or(0), Ordering::Relaxed);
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

// Type scale, shared by every page: page titles `text_2xl` bold (Home's greeting
// `text_3xl`), section titles `text_xl` bold, eyebrows `text_xs` semibold capitals,
// body `text_sm`/`text_base`. Spacing steps: 4, 8, 12, 16, 24, 32px.

/// A page's title row.
pub fn page_header(title: impl Into<SharedString>, cx: &App) -> Div {
    h_flex().w_full().gap_3().pb_5().child(
        div()
            .text_2xl()
            .font_weight(FontWeight::BOLD)
            .text_color(cx.theme().foreground)
            .child(title.into()),
    )
}

/// A section's title within a page.
pub fn section_title(title: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xl()
        .font_weight(FontWeight::BOLD)
        .text_color(cx.theme().foreground)
        .child(title.into())
}

/// Titles longer than this are likely cut off, so they get a tooltip.
const LONG_TITLE: usize = 40;

/// Shows `text` in full on hover when it's long enough to be truncated.
pub fn title_tooltip<E: StatefulInteractiveElement>(el: E, text: &str) -> E {
    if text.chars().count() <= LONG_TITLE {
        return el;
    }
    let text = SharedString::from(text.to_string());
    el.tooltip(move |window, cx| {
        gpui_kit::component::tooltip::Tooltip::new(text.clone()).build(window, cx)
    })
}

/// The middle of a page that's still loading: placeholder rows, for a page without
/// a placeholder of its own shape in `skeleton`.
#[allow(dead_code)]
pub fn loading(cx: &App) -> AnyElement {
    skeleton::episode_rows(8, cx)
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
    let accent = crate::theme::accent(cx);
    let dot = |size: f32, x: f32, y: f32, alpha: f32| {
        div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .size(px(size))
            .rounded_full()
            .bg(accent.opacity(alpha))
    };
    // Rings of the accent around the icon, with a few loose dots, like Phosphor's
    // duotone set.
    let art = div()
        .relative()
        .size(px(132.))
        .child(dot(132., 0., 0., 0.07))
        .child(dot(96., 18., 18., 0.12))
        .child(dot(10., 6., 22., 0.35))
        .child(dot(7., 116., 100., 0.3))
        .child(dot(5., 112., 14., 0.25))
        .child(
            div()
                .absolute()
                .left(px(36.))
                .top(px(36.))
                .size(px(60.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(cx.theme().background)
                .shadow_md()
                .child(
                    gpui_kit::component::Icon::new(icon)
                        .size(px(30.))
                        .text_color(accent),
                ),
        );
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_2()
        .child(art)
        .child(
            div()
                .pt_3()
                .text_lg()
                .font_weight(FontWeight::BOLD)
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

/// A row of choices, one selected, like tabs: on a muted track, the selection raised
/// and sliding between them.
pub fn segmented(
    id: impl Into<ElementId>,
    labels: Vec<SharedString>,
    selected: usize,
    on_select: impl Fn(&usize, &mut Window, &mut App) + 'static,
    _cx: &App,
) -> AnyElement {
    segmented::Segmented::new(id, labels, selected, on_select).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{clock, date, length_parts, plain_text};

    #[test]
    fn lengths() {
        assert_eq!(length_parts(7200), Some(("time.hours", 2, 0)));
        assert_eq!(length_parts(3900), Some(("time.hours_minutes", 1, 5)));
        assert_eq!(length_parts(20), Some(("time.minutes", 0, 1)));
        assert_eq!(length_parts(0), None);
    }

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
