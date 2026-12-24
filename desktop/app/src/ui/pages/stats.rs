//! Listening stats: how much, when, and what, for all time, this year or this month.

use chrono::Datelike as _;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::{LibraryStats, ListeningReport};

use crate::i18n::{t, tf, tn};
use crate::icons::Ph;
use crate::runtime;
use crate::session::Session;
use crate::ui::{Loadable, cover, page_header, section_title};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Period {
    AllTime,
    Year,
    Month,
}

const PERIODS: [Period; 3] = [Period::AllTime, Period::Year, Period::Month];

impl Period {
    fn label(self) -> &'static str {
        match self {
            Period::AllTime => "stats.all_time",
            Period::Year => "stats.this_year",
            Period::Month => "stats.this_month",
        }
    }

    /// Local days from the period's start to today.
    fn range(self) -> Option<(String, String)> {
        let today = chrono::Local::now().date_naive();
        let start = match self {
            Period::AllTime => return None,
            Period::Year => today.with_month(1)?.with_day(1)?,
            Period::Month => today.with_day(1)?,
        };
        Some((
            start.format("%Y-%m-%d").to_string(),
            today.format("%Y-%m-%d").to_string(),
        ))
    }
}

pub struct StatsPage {
    period: Period,
    library: Option<LibraryStats>,
    report: Loadable<ListeningReport>,
    _task: Option<Task<()>>,
    _library: Task<()>,
}

impl StatsPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let api = cx.global::<Session>().api();
        let request = runtime::spawn(async move { api.get_library_stats().await });
        let _library = cx.spawn(async move |this, cx| {
            if let Ok(Ok(library)) = request.await {
                this.update(cx, |page, cx| {
                    page.library = Some(library);
                    cx.notify();
                })
                .ok();
            }
        });
        let mut page = Self {
            period: Period::AllTime,
            library: None,
            report: Loadable::Loading,
            _task: None,
            _library,
        };
        page.load(cx);
        page
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.report = Loadable::Loading;
        let api = cx.global::<Session>().api();
        let range = self.period.range();
        let request = runtime::spawn(async move { api.get_listening_report(range).await });
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |page, cx| {
                page.report = match result {
                    Ok(Ok(report)) => Loadable::Ready(report),
                    Ok(Err(e)) => Loadable::Failed(e.to_string().into()),
                    Err(e) => Loadable::Failed(e.to_string().into()),
                };
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }
}

/// `12h 5m`, or `0m` for nothing.
fn hours(seconds: i64, cx: &App) -> SharedString {
    crate::ui::length(seconds, cx).unwrap_or_else(|| tf(cx, "time.minutes", &[("minutes", &0)]))
}

fn card(cx: &App) -> Div {
    v_flex().gap_3().p_5().rounded(px(14.)).bg(cx.theme().muted)
}

fn tile(icon: Ph, value: SharedString, label: SharedString, cx: &App) -> Div {
    let accent = crate::theme::accent(cx);
    card(cx)
        .flex_1()
        .min_w(px(120.))
        .gap_1()
        .child(Icon::new(icon).text_color(accent))
        .child(
            div()
                .pt_1()
                .text_2xl()
                .font_weight(FontWeight::BOLD)
                .child(value),
        )
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
}

/// Vertical bars, one per value, with labels under some of them.
fn bars(values: &[i64], labels: Vec<Option<SharedString>>, peak: Option<usize>, cx: &App) -> Div {
    let max = values.iter().copied().max().unwrap_or(0).max(1) as f32;
    let accent = crate::theme::accent(cx);
    let theme = cx.theme().clone();
    h_flex()
        .items_end()
        .gap_1()
        .h(px(150.))
        .children(values.iter().enumerate().map(|(i, &v)| {
            let height = (v as f32 / max * 120.).max(2.);
            let label = labels.get(i).cloned().flatten();
            v_flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .justify_end()
                .h_full()
                .gap_1()
                .child(
                    div()
                        .w_full()
                        .h(px(height))
                        .rounded_t(px(4.))
                        .bg(if Some(i) == peak {
                            accent
                        } else {
                            accent.opacity(0.45)
                        }),
                )
                .child(
                    div()
                        .h(px(14.))
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .children(label),
                )
        }))
}

/// A ranked list row: cover (or initial), name, detail, and time.
fn ranked(
    id: impl Into<ElementId>,
    art: &str,
    title: String,
    detail: SharedString,
    seconds: i64,
    cx: &App,
) -> Div {
    h_flex()
        .gap_3()
        .child(cover(id, art, px(40.), cx))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .truncate()
                        .child(title),
                )
                .child(
                    div()
                        .text_xs()
                        .truncate()
                        .text_color(cx.theme().muted_foreground)
                        .child(detail),
                ),
        )
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(hours(seconds, cx)),
        )
}

impl StatsPage {
    fn body(&self, report: &ListeningReport, cx: &mut Context<Self>) -> Div {
        let saved = &report.time_saved;
        let saved_total = saved.speed.max(0) + saved.silence + saved.ads;
        let tiles = h_flex()
            .flex_wrap()
            .gap_3()
            .child(tile(
                Ph::Headphones,
                hours(report.seconds, cx),
                t(cx, "stats.time_listened"),
                cx,
            ))
            .child(tile(
                Ph::Play,
                report.episodes.to_string().into(),
                t(cx, "stats.episodes_played"),
                cx,
            ))
            .child(tile(
                Ph::CalendarBlank,
                report.active_days.to_string().into(),
                t(cx, "stats.active_days"),
                cx,
            ))
            .child(tile(
                Ph::Fire,
                tn(cx, "stats.days", report.longest_streak),
                t(cx, "stats.longest_streak"),
                cx,
            ))
            .child(tile(
                Ph::Gauge,
                hours(saved_total, cx),
                t(cx, "stats.time_saved"),
                cx,
            ));

        let hour_peak = report
            .by_hour
            .iter()
            .enumerate()
            .max_by_key(|(_, v)| **v)
            .filter(|(_, v)| **v > 0)
            .map(|(i, _)| i);
        let hour_labels = (0..24)
            .map(|h| (h % 6 == 0).then(|| SharedString::from(format!("{h}"))))
            .collect();
        const DAYS: [&str; 7] = [
            "stats.sun",
            "stats.mon",
            "stats.tue",
            "stats.wed",
            "stats.thu",
            "stats.fri",
            "stats.sat",
        ];
        let dow_peak = report
            .by_dow
            .iter()
            .enumerate()
            .max_by_key(|(_, v)| **v)
            .filter(|(_, v)| **v > 0)
            .map(|(i, _)| i);
        let dow_labels = DAYS.iter().map(|k| Some(t(cx, k))).collect();

        let when = h_flex()
            .gap_3()
            .items_start()
            .child(
                card(cx)
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t(cx, "stats.by_hour")),
                    )
                    .when_some(hour_peak, |c, h| {
                        c.child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(tf(cx, "stats.peak_hour", &[("hour", &format!("{h}:00"))])),
                        )
                    })
                    .child(bars(&report.by_hour, hour_labels, hour_peak, cx)),
            )
            .child(
                card(cx)
                    .w(px(300.))
                    .flex_shrink_0()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t(cx, "stats.by_day")),
                    )
                    .child(bars(&report.by_dow, dow_labels, dow_peak, cx)),
            );

        let podcasts = card(cx)
            .flex_1()
            .min_w(px(280.))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t(cx, "stats.top_podcasts")),
            )
            .children(
                report
                    .top_podcasts
                    .iter()
                    .take(5)
                    .enumerate()
                    .map(|(i, p)| {
                        ranked(
                            ("stats-podcast", i),
                            &p.artwork,
                            p.name.clone(),
                            crate::i18n::tn(cx, "common.episode_count", p.episodes),
                            p.seconds,
                            cx,
                        )
                    }),
            );
        let episodes = card(cx)
            .flex_1()
            .min_w(px(280.))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t(cx, "stats.top_episodes")),
            )
            .children(
                report
                    .top_episodes
                    .iter()
                    .take(5)
                    .enumerate()
                    .map(|(i, e)| {
                        ranked(
                            ("stats-episode", i),
                            &e.artwork,
                            e.title.clone(),
                            e.podcast.clone().into(),
                            e.seconds,
                            cx,
                        )
                    }),
            );
        let people = (!report.top_people.is_empty()).then(|| {
            card(cx)
                .flex_1()
                .min_w(px(280.))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t(cx, "stats.top_people")),
                )
                .children(report.top_people.iter().take(5).enumerate().map(|(i, p)| {
                    ranked(
                        ("stats-person", i),
                        p.image.as_deref().unwrap_or_default(),
                        p.name.clone(),
                        crate::i18n::tn(cx, "common.episode_count", p.episodes),
                        p.seconds,
                        cx,
                    )
                }))
        });
        let top_category = report
            .top_categories
            .first()
            .map(|c| c.seconds)
            .unwrap_or(1)
            .max(1);
        let accent = crate::theme::accent(cx);
        let categories = (!report.top_categories.is_empty()).then(|| {
            card(cx)
                .flex_1()
                .min_w(px(280.))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t(cx, "stats.top_categories")),
                )
                .children(report.top_categories.iter().take(5).map(|c| {
                    let share = c.seconds as f32 / top_category as f32;
                    v_flex()
                        .gap_1()
                        .child(
                            h_flex()
                                .text_sm()
                                .child(div().flex_1().child(c.name.clone()))
                                .child(
                                    div()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(hours(c.seconds, cx)),
                                ),
                        )
                        .child(
                            div()
                                .h(px(6.))
                                .w_full()
                                .rounded_full()
                                .bg(accent.opacity(0.15))
                                .child(div().h_full().w(relative(share)).rounded_full().bg(accent)),
                        )
                }))
        });

        let saved_card = (saved_total > 0).then(|| {
            card(cx)
                .flex_1()
                .min_w(px(280.))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t(cx, "stats.time_saved")),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(tf(
                            cx,
                            "stats.time_saved_detail",
                            &[
                                ("speed", &hours(saved.speed.max(0), cx)),
                                ("silence", &hours(saved.silence, cx)),
                                ("ads", &hours(saved.ads, cx)),
                            ],
                        )),
                )
                .when_some(report.average_speed, |c, speed| {
                    c.child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(tf(
                                cx,
                                "stats.average_speed",
                                &[("speed", &format!("{speed:.2}×"))],
                            )),
                    )
                })
        });

        let library = self.library.as_ref().map(|lib| {
            h_flex()
                .flex_wrap()
                .gap_3()
                .child(tile(
                    Ph::MicrophoneStage,
                    lib.podcasts_added.to_string().into(),
                    t(cx, "stats.podcasts_followed"),
                    cx,
                ))
                .child(tile(
                    Ph::BookmarkSimple,
                    lib.episodes_saved.to_string().into(),
                    t(cx, "stats.episodes_saved"),
                    cx,
                ))
                .child(tile(
                    Ph::DownloadSimple,
                    lib.episodes_downloaded.to_string().into(),
                    t(cx, "stats.episodes_downloaded"),
                    cx,
                ))
                .when(!lib.user_created.is_empty(), |row| {
                    row.child(tile(
                        Ph::UserCircle,
                        crate::ui::date(&lib.user_created).into(),
                        t(cx, "stats.member_since"),
                        cx,
                    ))
                })
        });

        v_flex()
            .gap_4()
            .child(tiles)
            .child(when)
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .items_start()
                    .child(podcasts)
                    .child(episodes),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .items_start()
                    .children(people)
                    .children(categories)
                    .children(saved_card),
            )
            .when_some(report.recorded_since.clone(), |col, since| {
                col.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(tf(
                            cx,
                            "stats.recorded_since",
                            &[("date", &crate::ui::date(&since))],
                        )),
                )
            })
            .when_some(library, |col, library| {
                col.child(
                    div()
                        .pt_4()
                        .child(section_title(t(cx, "stats.library"), cx)),
                )
                .child(library)
            })
    }
}

impl Render for StatsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = PERIODS.iter().position(|p| *p == self.period).unwrap_or(0);
        let page = cx.entity().downgrade();
        let switcher = crate::ui::segmented(
            "stats-period",
            PERIODS.iter().map(|p| t(cx, p.label())).collect(),
            selected,
            move |i, _, cx| {
                page.update(cx, |page, cx| {
                    if let Some(period) = PERIODS.get(*i).copied()
                        && period != page.period
                    {
                        page.period = period;
                        page.load(cx);
                    }
                })
                .ok();
            },
            cx,
        );
        // With nothing played there's no story to tell.
        let played = !(self.period == Period::AllTime
            && matches!(&self.report, Loadable::Ready(r) if r.seconds == 0 && r.episodes == 0));
        let body = match &self.report {
            Loadable::Loading => crate::ui::skeleton::episode_rows(6, cx),
            Loadable::Failed(e) => crate::ui::failed(e, cx),
            Loadable::Ready(report) if report.seconds == 0 && report.episodes == 0 => {
                crate::ui::empty(
                    Ph::ChartBar,
                    t(cx, "stats.empty_title"),
                    t(cx, "stats.empty_body"),
                    cx,
                )
            }
            Loadable::Ready(report) => {
                let report = report.clone();
                self.body(&report, cx).into_any_element()
            }
        };
        div()
            .id("stats")
            .size_full()
            .overflow_y_scroll()
            .px_8()
            .pt_6()
            .pb_10()
            .child(
                page_header(t(cx, "nav.stats"), cx)
                    .child(div().flex_1())
                    .child(switcher),
            )
            .child(
                div()
                    .max_w(px(1100.))
                    .when(played, |col| col.child(crate::ui::rewind::banner(cx)))
                    .child(body),
            )
    }
}
