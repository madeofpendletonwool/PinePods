//! Rewind: a month's or a year's listening, told a slide at a time.

use chrono::{Datelike as _, NaiveDate};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::{ReportEpisode, Rewind};

use crate::i18n::{date_in, t, tf};
use crate::icons::Ph;
use crate::ui::request::{http, load};
use crate::ui::{Labelled as _, Loadable, cover};

actions!(rewind, [NextSlide, PreviousSlide]);

const KEYS: &str = "Rewind";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("right", NextSlide, Some(KEYS)),
        KeyBinding::new("space", NextSlide, Some(KEYS)),
        KeyBinding::new("left", PreviousSlide, Some(KEYS)),
    ]);
}

fn first_day(period: &str) -> Option<NaiveDate> {
    let (year, month) = period.split_once('-').unwrap_or((period, "1"));
    NaiveDate::from_ymd_opt(year.parse().ok()?, month.parse().ok()?, 1)
}

/// `2026` or `2026-11` as "2026" or "November 2026".
pub fn period_label(period: &str, cx: &App) -> String {
    match first_day(period) {
        Some(day) if period.contains('-') => date_in(cx, day, "%B %Y"),
        _ => period.to_string(),
    }
}

/// The period before, to compare with: "October" or "2025".
fn previous_label(period: &str, cx: &App) -> String {
    let Some(day) = first_day(period) else {
        return String::new();
    };
    if period.contains('-') {
        day.pred_opt()
            .map(|before| date_in(cx, before, "%B"))
            .unwrap_or_default()
    } else {
        (day.year() - 1).to_string()
    }
}

/// How listening changed, in percent.
fn change(now: i64, before: i64) -> Option<i64> {
    (now > 0 && before > 0).then(|| ((now - before) as f64 / before as f64 * 100.).round() as i64)
}

/// The kind of listener the busiest hour makes you.
fn listener(hour: usize) -> (&'static str, Ph) {
    match hour {
        5..=8 => ("rewind.kind_early_riser", Ph::SunHorizon),
        9..=11 => ("rewind.kind_morning", Ph::Sun),
        12..=16 => ("rewind.kind_afternoon", Ph::Sun),
        17..=20 => ("rewind.kind_evening", Ph::Moon),
        _ => ("rewind.kind_night_owl", Ph::MoonStars),
    }
}

fn peak(values: &[i64]) -> Option<usize> {
    let (at, most) = values.iter().enumerate().max_by_key(|(_, v)| **v)?;
    (*most > 0).then_some(at)
}

pub fn open(period: String, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| Story::new(period, cx));
    window.open_dialog(cx, move |dialog, window, cx| {
        let focus = view.read(cx).focus.clone();
        if !focus.contains_focused(window, cx) {
            focus.focus(window, cx);
        }
        dialog.w(px(460.)).p_0().child(view.clone())
    });
}

struct Story {
    period: String,
    rewind: Loadable<Rewind>,
    slide: usize,
    focus: FocusHandle,
    _load: Task<()>,
}

/// One slide: a small line on top, then whatever it's about.
struct Slide {
    hue: f32,
    kicker: SharedString,
    parts: Vec<AnyElement>,
}

impl Story {
    fn new(period: String, cx: &mut Context<Self>) -> Self {
        let http = http(cx);
        let wanted = period.clone();
        let _load = load(
            cx,
            async move { http.rewind(&wanted).await },
            |story: &mut Self, result, _| {
                story.rewind = match result {
                    Ok(rewind) => Loadable::Ready(rewind),
                    Err(e) => Loadable::Failed(e),
                };
            },
        );
        Self {
            period,
            rewind: Loadable::Loading,
            // For looking at one slide.
            slide: std::env::var("PINEPODS_DEV_SLIDE")
                .ok()
                .and_then(|n| n.parse().ok())
                .unwrap_or(0),
            focus: cx.focus_handle(),
            _load,
        }
    }

    fn slides(&self, rewind: &Rewind, cx: &App) -> Vec<Slide> {
        let report = &rewind.report;
        let label = period_label(&self.period, cx);
        let mut slides = vec![Slide {
            hue: 0.42,
            kicker: t(cx, "rewind.intro_kicker"),
            parts: vec![
                img("images/logo.png").size(px(84.)).into_any_element(),
                title(tf(cx, "rewind.intro_title", &[("period", &label)])),
                text(t(cx, "rewind.intro_sub")),
            ],
        }];
        if report.seconds <= 0 {
            slides.push(Slide {
                hue: 0.6,
                kicker: SharedString::default(),
                parts: vec![
                    title(t(cx, "rewind.empty_title")),
                    text(tf(cx, "rewind.empty_sub", &[("period", &label)])),
                ],
            });
            return slides;
        }

        let mut parts = vec![big_time(report.seconds, cx)];
        let days = report.seconds / 86_400;
        if days >= 1 {
            parts.push(text(tf(cx, "rewind.time_days", &[("days", &days)])));
        }
        parts.push(
            h_flex()
                .flex_wrap()
                .justify_center()
                .gap_2()
                .child(chip(tf(
                    cx,
                    "rewind.n_podcasts",
                    &[("n", &report.podcasts)],
                )))
                .child(chip(tf(
                    cx,
                    "rewind.n_episodes",
                    &[("n", &report.episodes)],
                )))
                .when(report.finished > 0, |row| {
                    row.child(chip(tf(
                        cx,
                        "rewind.n_finished",
                        &[("n", &report.finished)],
                    )))
                })
                .into_any_element(),
        );
        if let Some(pct) = change(report.seconds, rewind.previous_seconds) {
            let key = if pct >= 0 {
                "rewind.more_than"
            } else {
                "rewind.less_than"
            };
            parts.push(text(tf(
                cx,
                key,
                &[
                    ("pct", &pct.abs()),
                    ("period", &previous_label(&self.period, cx)),
                ],
            )));
        }
        slides.push(Slide {
            hue: 0.58,
            kicker: t(cx, "rewind.time_kicker"),
            parts,
        });

        if let Some(first) = &rewind.first_play {
            slides.push(Slide {
                hue: 0.08,
                kicker: tf(cx, "rewind.first_kicker", &[("period", &label)]),
                parts: vec![episode("rewind-first", first, cx)],
            });
        }
        if let Some(top) = report.top_podcasts.first() {
            let share = (top.seconds as f64 / report.seconds as f64 * 100.).round() as i64;
            let mut parts = vec![
                cover("rewind-top", &top.artwork, px(190.), cx),
                title(top.name.clone().into()),
                text(tf(
                    cx,
                    "rewind.top_show_sub",
                    &[("time", &time(top.seconds, cx)), ("n", &top.episodes)],
                )),
            ];
            if share >= 5 && report.top_podcasts.len() > 1 {
                parts.push(text(tf(cx, "rewind.top_show_share", &[("pct", &share)])));
            }
            slides.push(Slide {
                hue: 0.75,
                kicker: t(cx, "rewind.top_show_kicker"),
                parts,
            });
        }
        if report.top_podcasts.len() >= 3 {
            let rows = report.top_podcasts.iter().take(5).enumerate();
            let rows = rows.map(|(i, podcast)| {
                h_flex()
                    .gap_3()
                    .child(div().w(px(18.)).text_right().child((i + 1).to_string()))
                    .child(cover(("rewind-podcast", i), &podcast.artwork, px(44.), cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(podcast.name.clone()),
                    )
                    .child(div().text_sm().child(time(podcast.seconds, cx)))
            });
            slides.push(Slide {
                hue: 0.68,
                kicker: t(cx, "rewind.top_shows_kicker"),
                parts: vec![v_flex().w_full().gap_3().children(rows).into_any_element()],
            });
        }
        if let Some(top) = report.top_episodes.first() {
            slides.push(Slide {
                hue: 0.03,
                kicker: t(cx, "rewind.top_episode_kicker"),
                parts: vec![
                    episode("rewind-episode", top, cx),
                    text(tf(
                        cx,
                        "rewind.top_episode_sub",
                        &[("time", &time(top.seconds, cx))],
                    )),
                ],
            });
        }
        if let Some(best) = rewind.new_podcasts.first() {
            let count = rewind.new_podcast_count;
            let unit = if count == 1 {
                "rewind.new_show"
            } else {
                "rewind.new_shows"
            };
            let covers = rewind.new_podcasts.iter().take(5).enumerate();
            slides.push(Slide {
                hue: 0.33,
                kicker: t(cx, "rewind.new_kicker"),
                parts: vec![
                    big(count.to_string(), t(cx, unit)),
                    h_flex()
                        .gap_2()
                        .children(
                            covers.map(|(i, p)| cover(("rewind-new", i), &p.artwork, px(60.), cx)),
                        )
                        .into_any_element(),
                    text(tf(cx, "rewind.new_sub", &[("name", &best.name)])),
                ],
            });
        }
        if let Some(genre) = report.top_categories.first() {
            let total: i64 = report.top_categories.iter().map(|c| c.seconds).sum();
            let rows = report.top_categories.iter().take(5).map(|category| {
                let part = category.seconds as f32 / total.max(1) as f32;
                h_flex()
                    .gap_3()
                    .text_sm()
                    .child(div().w(px(110.)).truncate().child(category.name.clone()))
                    .child(
                        div()
                            .flex_1()
                            .h(px(8.))
                            .rounded_full()
                            .bg(white().opacity(0.18))
                            .child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .bg(white())
                                    .w(relative(part.max(0.03))),
                            ),
                    )
                    .child(
                        div()
                            .w(px(40.))
                            .text_right()
                            .child(format!("{:.0}%", part * 100.)),
                    )
            });
            slides.push(Slide {
                hue: 0.9,
                kicker: t(cx, "rewind.genres_kicker"),
                parts: vec![
                    title(genre.name.clone().into()),
                    v_flex().w_full().gap_3().children(rows).into_any_element(),
                ],
            });
        }
        if !report.top_people.is_empty() {
            let people = report.top_people.iter().take(3).enumerate();
            let people = people.map(|(i, person)| {
                v_flex()
                    .w(px(120.))
                    .items_center()
                    .gap_1()
                    .child(crate::ui::people::avatar(
                        ("rewind-person", i),
                        person.image.as_deref(),
                        px(88.),
                        cx,
                    ))
                    .child(
                        div()
                            .w_full()
                            .text_center()
                            .font_weight(FontWeight::MEDIUM)
                            .line_clamp(2)
                            .child(person.name.clone()),
                    )
                    .child(div().text_sm().child(time(person.seconds, cx)))
            });
            slides.push(Slide {
                hue: 0.5,
                kicker: t(cx, "rewind.people_kicker"),
                parts: vec![
                    h_flex()
                        .items_start()
                        .gap_3()
                        .children(people)
                        .into_any_element(),
                ],
            });
        }
        if let Some(hour) = peak(&report.by_hour) {
            let (kind, icon) = listener(hour);
            let most = report.by_hour[hour].max(1) as f32;
            let bars = report.by_hour.iter().enumerate().map(|(h, seconds)| {
                div()
                    .flex_1()
                    .h(relative((*seconds as f32 / most).max(0.03)))
                    .rounded_t(px(3.))
                    .bg(white().opacity(if h == hour { 1. } else { 0.35 }))
            });
            let at = chrono::NaiveTime::from_hms_opt(hour as u32, 0, 0)
                .map(|t| t.format("%H:%M").to_string())
                .unwrap_or_default();
            slides.push(Slide {
                hue: 0.65,
                kicker: t(cx, "rewind.when_kicker"),
                parts: vec![
                    Icon::new(icon).size(px(64.)).into_any_element(),
                    title(t(cx, kind)),
                    text(tf(cx, "rewind.when_sub", &[("hour", &at)])),
                    h_flex()
                        .w_full()
                        .h(px(90.))
                        .items_end()
                        .gap_1()
                        .children(bars)
                        .into_any_element(),
                ],
            });
        }
        let mut parts = Vec::new();
        if report.longest_streak > 1 {
            parts.push(big(
                report.longest_streak.to_string(),
                t(cx, "rewind.days_in_a_row"),
            ));
        }
        if let Some(day) = &report.biggest_day {
            parts.push(text(tf(
                cx,
                "rewind.biggest_day",
                &[
                    ("date", &crate::ui::date(&format!("{}T00:00:00", day.date))),
                    ("time", &time(day.seconds, cx)),
                ],
            )));
        }
        if !parts.is_empty() {
            if report.active_days > 1 {
                parts.push(text(tf(
                    cx,
                    "rewind.active_days",
                    &[("n", &report.active_days)],
                )));
            }
            slides.push(Slide {
                hue: 0.05,
                kicker: if report.longest_streak > 1 {
                    t(cx, "rewind.streak_kicker")
                } else {
                    SharedString::default()
                },
                parts,
            });
        }
        let saved = &report.time_saved;
        let saved = saved.speed.max(0) + saved.silence + saved.ads;
        let speed = report.average_speed.filter(|s| (s - 1.).abs() >= 0.05);
        if saved >= 60 || speed.is_some() {
            let mut parts = Vec::new();
            if let Some(speed) = speed {
                parts.push(big(format!("{speed:.2}x"), t(cx, "rewind.habit_speed")));
            }
            if saved >= 60 {
                parts.push(big(
                    time(saved, cx).to_string(),
                    t(cx, "rewind.habit_saved"),
                ));
            }
            slides.push(Slide {
                hue: 0.45,
                kicker: t(cx, "rewind.habits_kicker"),
                parts,
            });
        }
        slides
    }

    fn turn(&mut self, by: isize, count: usize, cx: &mut Context<Self>) {
        self.slide = self
            .slide
            .saturating_add_signed(by)
            .min(count.saturating_sub(1));
        cx.notify();
    }
}

fn time(seconds: i64, cx: &App) -> SharedString {
    crate::ui::length(seconds, cx).unwrap_or_else(|| tf(cx, "time.minutes", &[("minutes", &0)]))
}

fn title(words: SharedString) -> AnyElement {
    div()
        .text_2xl()
        .font_weight(FontWeight::BOLD)
        .text_center()
        .line_clamp(3)
        .child(words)
        .into_any_element()
}

fn text(words: SharedString) -> AnyElement {
    div()
        .text_center()
        .text_color(white().opacity(0.85))
        .child(words)
        .into_any_element()
}

fn chip(words: SharedString) -> Div {
    div()
        .px_3()
        .py_1()
        .rounded_full()
        .bg(white().opacity(0.16))
        .text_sm()
        .child(words)
}

fn big(value: String, unit: SharedString) -> AnyElement {
    v_flex()
        .items_center()
        .child(
            div()
                .text_size(px(60.))
                .line_height(px(66.))
                .font_weight(FontWeight::BOLD)
                .child(value),
        )
        .child(div().text_lg().text_center().child(unit))
        .into_any_element()
}

fn big_time(seconds: i64, cx: &App) -> AnyElement {
    if seconds >= 3600 {
        let hours = seconds as f64 / 3600.;
        let value = if hours < 10. {
            format!("{hours:.1}")
        } else {
            format!("{hours:.0}")
        };
        big(value, t(cx, "rewind.hours"))
    } else {
        let minutes = (seconds / 60).max(1);
        let unit = if minutes == 1 {
            "rewind.minutes_one"
        } else {
            "rewind.minutes"
        };
        big(minutes.to_string(), t(cx, unit))
    }
}

fn episode(id: &'static str, episode: &ReportEpisode, cx: &App) -> AnyElement {
    v_flex()
        .items_center()
        .gap_3()
        .child(cover(id, &episode.artwork, px(170.), cx))
        .child(title(episode.title.clone().into()))
        .child(text(episode.podcast.clone().into()))
        .into_any_element()
}

impl Render for Story {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let radius = cx.theme().radius_lg;
        let frame = v_flex()
            .h(px(600.))
            .w_full()
            .track_focus(&self.focus)
            .key_context(KEYS)
            .rounded(radius)
            .text_color(white());
        let rewind = match &self.rewind {
            Loadable::Loading => {
                return frame
                    .bg(hsla(0.42, 0.3, 0.2, 1.))
                    .items_center()
                    .justify_center()
                    .child(Spinner::new().color(white()));
            }
            Loadable::Failed(_) => {
                return frame
                    .bg(hsla(0.6, 0.2, 0.2, 1.))
                    .items_center()
                    .justify_center()
                    .child(t(cx, "rewind.error"));
            }
            Loadable::Ready(rewind) => rewind,
        };
        let slides = self.slides(rewind, cx);
        let count = slides.len();
        let at = self.slide.min(count - 1);
        let Slide { hue, kicker, parts } = slides.into_iter().nth(at).expect("within the count");
        let dots = (0..count).map(|i| {
            div()
                .flex_1()
                .h(px(3.))
                .rounded_full()
                .bg(white().opacity(if i <= at { 0.95 } else { 0.3 }))
        });
        let turn = |id: &'static str,
                    icon: Ph,
                    key: &str,
                    by: isize,
                    off: bool,
                    cx: &mut Context<Self>| {
            Button::new(id)
                .icon(Icon::new(icon).text_color(white()))
                .ghost()
                .disabled(off)
                .labelled(t(cx, key))
                .on_click(cx.listener(move |story, _, _, cx| story.turn(by, count, cx)))
        };
        frame
            .on_action(cx.listener(move |story, _: &NextSlide, _, cx| story.turn(1, count, cx)))
            .on_action(
                cx.listener(move |story, _: &PreviousSlide, _, cx| story.turn(-1, count, cx)),
            )
            .bg(linear_gradient(
                160.,
                linear_color_stop(hsla(hue, 0.55, 0.36, 1.), 0.),
                linear_color_stop(hsla((hue + 0.1) % 1., 0.6, 0.16, 1.), 1.),
            ))
            .p_5()
            .pt(px(44.))
            .child(h_flex().gap_1().children(dots))
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .items_center()
                    .justify_center()
                    .gap_5()
                    .px_4()
                    .child(
                        div()
                            .text_center()
                            .text_color(white().opacity(0.8))
                            .font_weight(FontWeight::MEDIUM)
                            .child(kicker),
                    )
                    .children(parts)
                    .with_animation(
                        ("rewind-slide", at),
                        Animation::new(std::time::Duration::from_millis(350))
                            .with_easing(ease_out_quint()),
                        |slide, delta| slide.opacity(delta).pt(px(16. * (1. - delta))),
                    ),
            )
            .child(
                h_flex()
                    .justify_between()
                    .child(turn(
                        "rewind-back",
                        Ph::CaretLeft,
                        "rewind.previous",
                        -1,
                        at == 0,
                        cx,
                    ))
                    .child(turn(
                        "rewind-next",
                        Ph::CaretRight,
                        "rewind.next",
                        1,
                        at + 1 == count,
                        cx,
                    )),
            )
    }
}

/// The invitation on the Stats page: this year and the last few months.
pub fn banner(cx: &App) -> impl IntoElement {
    let today = chrono::Local::now().date_naive();
    let mut periods = vec![today.year().to_string(), today.format("%Y-%m").to_string()];
    let mut month = today;
    for _ in 0..2 {
        if let Some(before) = month.with_day(1).and_then(|d| d.pred_opt()) {
            month = before;
            periods.push(before.format("%Y-%m").to_string());
        }
    }
    let picks = periods.into_iter().map(|period| {
        let label = period_label(&period, cx);
        Button::new(SharedString::from(format!("rewind-{period}")))
            .label(label)
            .on_click(move |_, window, cx| open(period.clone(), window, cx))
    });
    h_flex()
        .flex_wrap()
        .justify_between()
        .gap_4()
        .p_5()
        .mb_4()
        .rounded(px(14.))
        .text_color(white())
        .bg(linear_gradient(
            110.,
            linear_color_stop(hsla(0.44, 0.5, 0.3, 1.), 0.),
            linear_color_stop(hsla(0.62, 0.5, 0.3, 1.), 1.),
        ))
        .child(
            v_flex()
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::BOLD)
                        .child(t(cx, "rewind.banner_title")),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(white().opacity(0.85))
                        .child(t(cx, "rewind.banner_body")),
                ),
        )
        .child(h_flex().flex_wrap().gap_2().children(picks))
}

#[cfg(test)]
mod tests {
    use super::{change, first_day, peak};

    #[test]
    fn compares_periods() {
        assert_eq!(change(150, 100), Some(50));
        assert_eq!(change(50, 100), Some(-50));
        assert_eq!(change(50, 0), None);
        assert_eq!(peak(&[0, 4, 2]), Some(1));
        assert_eq!(peak(&[0, 0]), None);
        assert_eq!(first_day("2026-11").unwrap().to_string(), "2026-11-01");
        assert_eq!(first_day("2026").unwrap().to_string(), "2026-01-01");
        assert_eq!(first_day("nonsense"), None);
    }
}
