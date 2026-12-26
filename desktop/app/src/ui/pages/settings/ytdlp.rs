//! The server's yt-dlp, which YouTube channels need.

use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::switch::Switch;
use gpui_kit::*;
use pinepods_core::api::YtDlp;

use super::{group, load, notify_done, notify_error, row, send};
use crate::i18n::{t, tf};
use crate::icons::Ph;
use crate::ui::podcast_settings::choice;
use crate::ui::request::http;

const CHANNELS: [&str; 2] = ["stable", "nightly"];

pub struct YtDlpRows {
    state: Option<YtDlp>,
    updating: bool,
    _load: Task<()>,
}

impl YtDlpRows {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut rows = Self {
            state: None,
            updating: false,
            _load: Task::ready(()),
        };
        rows.reload(cx);
        rows
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let http = http(cx);
        self._load = load(
            cx,
            async move { http.ytdlp().await },
            |rows: &mut Self, result, _| rows.state = result.ok(),
        );
    }

    fn save(&mut self, auto: bool, channel: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = &mut self.state else { return };
        let before = state.clone();
        state.settings.auto_update = auto;
        state.settings.channel = channel.clone();
        cx.notify();
        let http = http(cx);
        send(
            window,
            cx,
            async move { http.set_ytdlp(auto, &channel).await },
            move |rows: &mut Self, result, window, cx| {
                if let Err(e) = result {
                    rows.state = Some(before);
                    notify_error(e, window, cx);
                }
            },
        );
    }

    fn update_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.updating = true;
        cx.notify();
        let http = http(cx);
        send(
            window,
            cx,
            async move { http.update_ytdlp().await },
            |rows: &mut Self, result, window, cx| {
                rows.updating = false;
                match result {
                    Ok(()) => notify_done("ytdlp.updated", window, cx),
                    Err(e) => notify_error(e, window, cx),
                }
                rows.reload(cx);
            },
        );
    }
}

impl Render for YtDlpRows {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(state) = self.state.clone() else {
            return div().into_any_element();
        };
        let settings = state.settings;
        let version = match &state.version {
            Some(version) => tf(cx, "ytdlp.version", &[("version", version)]),
            None => t(cx, "ytdlp.missing"),
        };
        let auto = settings.auto_update;
        let page = cx.entity().downgrade();
        let channels = CHANNELS
            .map(|c| (t(cx, &format!("ytdlp.{c}")), settings.channel == c))
            .to_vec();
        let channel = settings.channel.clone();
        group(t(cx, "ytdlp.title"), cx)
            .child(row(
                version,
                settings.last_result.map(SharedString::from),
                Button::new("ytdlp-update")
                    .icon(Ph::ArrowsClockwise)
                    .label(t(cx, "ytdlp.update"))
                    .small()
                    .outline()
                    .loading(self.updating)
                    .on_click(cx.listener(|rows, _, window, cx| rows.update_now(window, cx))),
                cx,
            ))
            .child(row(
                t(cx, "ytdlp.auto"),
                Some(t(cx, "ytdlp.auto_body")),
                Switch::new("ytdlp-auto")
                    .checked(auto)
                    .on_click(cx.listener(move |rows, on: &bool, window, cx| {
                        rows.save(*on, channel.clone(), window, cx)
                    })),
                cx,
            ))
            .child(row(
                t(cx, "ytdlp.channel"),
                Some(t(cx, "ytdlp.channel_body")),
                choice("ytdlp-channel", channels, move |i, window, cx| {
                    page.update(cx, |rows, cx| {
                        rows.save(auto, CHANNELS[i].to_string(), window, cx)
                    })
                    .ok();
                }),
                cx,
            ))
            .into_any_element()
    }
}
