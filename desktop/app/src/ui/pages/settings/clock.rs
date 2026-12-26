//! How the account writes dates and times, and its time zone.

use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::*;
use pinepods_core::api::AccountClock;

use super::{group, load, notify_error, row, send};
use crate::i18n::{t, tf};
use crate::ui::podcast_settings::choice;
use crate::ui::request::http;
use crate::ui::{DATE_FORMATS, set_date_format};

pub struct ClockRows {
    clock: Option<AccountClock>,
    _load: Task<()>,
}

#[derive(Clone)]
enum Save {
    Zone(String),
    Hours(i64),
    Dates(&'static str),
}

impl ClockRows {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let http = http(cx);
        let _load = load(
            cx,
            async move { http.account_clock().await },
            |rows: &mut Self, result, _| rows.clock = result.ok(),
        );
        Self { clock: None, _load }
    }

    fn save(&mut self, save: Save, window: &mut Window, cx: &mut Context<Self>) {
        let Some(clock) = &mut self.clock else { return };
        let before = clock.clone();
        match save.clone() {
            Save::Zone(zone) => clock.timezone = zone,
            Save::Hours(hours) => clock.timeformat = hours,
            Save::Dates(format) => clock.dateformat = format.into(),
        }
        set_date_format(&clock.dateformat);
        cx.refresh_windows();
        let http = http(cx);
        send(
            window,
            cx,
            async move {
                match save {
                    Save::Zone(zone) => http.set_timezone(&zone).await,
                    Save::Hours(hours) => http.set_time_format(hours).await,
                    Save::Dates(format) => http.set_date_format(format).await,
                }
            },
            move |rows: &mut Self, result, window, cx| {
                if let Err(e) = result {
                    set_date_format(&before.dateformat);
                    rows.clock = Some(before);
                    notify_error(e, window, cx);
                }
            },
        );
    }
}

impl Render for ClockRows {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(clock) = self.clock.clone() else {
            return div().into_any_element();
        };
        let page = cx.entity().downgrade();
        let pick = move |save: Save, window: &mut Window, cx: &mut App| {
            page.update(cx, |rows, cx| rows.save(save, window, cx)).ok();
        };
        let today = chrono::Local::now();
        let dates = DATE_FORMATS
            .iter()
            .map(|(name, format)| {
                (
                    today.format(format).to_string().into(),
                    *name == clock.dateformat,
                )
            })
            .collect();
        let hours = [12, 24]
            .map(|h| {
                (
                    tf(cx, "settings.clock_hours", &[("hours", &h)]),
                    clock.timeformat == h,
                )
            })
            .to_vec();
        let here = iana_time_zone::get_timezone().ok();
        let elsewhere = here.clone().filter(|here| *here != clock.timezone);
        let zone_button = elsewhere.map(|here| {
            let label = tf(cx, "settings.clock_use_here", &[("zone", &here)]);
            Button::new("use-zone")
                .label(label)
                .small()
                .outline()
                .on_click(cx.listener(move |rows, _, window, cx| {
                    rows.save(Save::Zone(here.clone()), window, cx)
                }))
        });
        let pick_hours = pick.clone();
        group(t(cx, "settings.clock"), cx)
            .child(row(
                t(cx, "settings.clock_dates"),
                None,
                choice("date-format", dates, move |i, window, cx| {
                    pick(Save::Dates(DATE_FORMATS[i].0), window, cx)
                }),
                cx,
            ))
            .child(row(
                t(cx, "settings.clock_times"),
                None,
                choice("time-format", hours, move |i, window, cx| {
                    pick_hours(Save::Hours([12, 24][i]), window, cx)
                }),
                cx,
            ))
            .child(row(
                t(cx, "settings.clock_zone"),
                Some(clock.timezone.into()),
                div().children(zone_button),
                cx,
            ))
            .into_any_element()
    }
}
