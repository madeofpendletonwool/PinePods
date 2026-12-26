//! Server-wide switches: downloads, sign-up, how new episodes are found.

use gpui_kit::component::button::Button;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::bulk::DownloadExtras;
use pinepods_core::api::{ApiError, UpdateServices};

use super::networks::TrustedNetworks;
use super::ytdlp::YtDlpRows;
use super::{api, failed, group, load, note, notify_done, notify_error, row, send, spinner, when};
use crate::i18n::{t, tf};
use crate::icons::Ph;
use crate::ui::Loadable;
use crate::ui::podcast_settings::choice;

const FORMATS: [(&str, &str); 4] = [
    ("both", "JSON + XML"),
    ("json", "JSON"),
    ("xml", "XML"),
    ("ffmetadata", "FFmetadata"),
];

#[derive(Clone)]
struct State {
    downloads: bool,
    self_service: bool,
    services: UpdateServices,
    /// RSS feeds for other apps; `None` when the server doesn't say.
    feeds: Option<bool>,
    /// Covers and details saved beside downloads.
    extras: Option<DownloadExtras>,
}

#[derive(Clone, Copy)]
enum Switched {
    Downloads,
    SelfService,
    Feeds,
    Podping(bool),
}

pub struct ServerSection {
    state: Loadable<State>,
    refreshing: bool,
    ytdlp: Entity<YtDlpRows>,
    networks: Entity<TrustedNetworks>,
    _task: Task<()>,
}

impl ServerSection {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let api = api(cx);
        let _task = load(
            cx,
            async move {
                Ok::<_, ApiError>(State {
                    downloads: api.server_downloads_enabled().await?,
                    self_service: api.self_service_enabled().await?,
                    services: api.get_update_services().await?,
                    feeds: api.http().feeds_enabled().await.ok(),
                    extras: api.http().download_extras().await.ok(),
                })
            },
            |section: &mut Self, result, _| {
                section.state = match result {
                    Ok(state) => Loadable::Ready(state),
                    Err(e) => Loadable::Failed(e),
                }
            },
        );
        Self {
            state: Loadable::Loading,
            refreshing: false,
            ytdlp: cx.new(YtDlpRows::new),
            networks: cx.new(|cx| TrustedNetworks::new(window, cx)),
            _task,
        }
    }

    fn switch(&mut self, which: Switched, window: &mut Window, cx: &mut Context<Self>) {
        let Loadable::Ready(state) = &mut self.state else {
            return;
        };
        let before = state.clone();
        match which {
            Switched::Downloads => state.downloads = !state.downloads,
            Switched::SelfService => state.self_service = !state.self_service,
            Switched::Feeds => state.feeds = state.feeds.map(|on| !on),
            Switched::Podping(on) => state.services.podping.enabled = on,
        }
        cx.notify();
        let api = api(cx);
        send(
            window,
            cx,
            async move {
                match which {
                    // These endpoints flip the setting.
                    Switched::Downloads => api.toggle_server_downloads().await.map(|()| None),
                    Switched::SelfService => api.toggle_self_service().await.map(|()| None),
                    Switched::Feeds => api.http().toggle_feeds().await.map(|()| None),
                    Switched::Podping(on) => api.set_podping(on).await.map(Some),
                }
            },
            move |section: &mut Self, result, window, cx| match result {
                Ok(Some(services)) => {
                    if let Loadable::Ready(state) = &mut section.state {
                        state.services = services;
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    section.state = Loadable::Ready(before);
                    notify_error(e, window, cx);
                }
            },
        );
    }

    fn save_extras(&mut self, extras: DownloadExtras, window: &mut Window, cx: &mut Context<Self>) {
        let Loadable::Ready(state) = &mut self.state else {
            return;
        };
        let before = state.extras.replace(extras.clone());
        cx.notify();
        let api = api(cx);
        send(
            window,
            cx,
            async move { api.http().set_download_extras(&extras).await },
            move |section: &mut Self, result, window, cx| {
                if let Err(e) = result {
                    if let Loadable::Ready(state) = &mut section.state {
                        state.extras = before;
                    }
                    notify_error(e, window, cx);
                }
            },
        );
    }

    /// What's saved next to each download.
    fn extras(&self, extras: &DownloadExtras, cx: &mut Context<Self>) -> Div {
        type Set = fn(&mut DownloadExtras, bool);
        let toggle = |id: &'static str, on: bool, set: Set, cx: &mut Context<Self>| {
            let extras = extras.clone();
            Switch::new(id).checked(on).on_click(cx.listener(
                move |section, on: &bool, window, cx| {
                    let mut extras = extras.clone();
                    set(&mut extras, *on);
                    section.save_extras(extras, window, cx)
                },
            ))
        };
        let format = {
            let view = cx.entity().downgrade();
            let extras = extras.clone();
            let choices = FORMATS
                .iter()
                .map(|(name, label)| ((*label).into(), *name == extras.metadata_format))
                .collect();
            choice("extras-format", choices, move |i, window, cx| {
                let extras = DownloadExtras {
                    metadata_format: FORMATS[i].0.into(),
                    ..extras.clone()
                };
                view.update(cx, |section, cx| section.save_extras(extras, window, cx))
                    .ok();
            })
        };
        group(t(cx, "settings.extras"), cx)
            .child(note(t(cx, "settings.extras_body"), cx))
            .child(row(
                t(cx, "settings.extras_folder_cover"),
                None,
                toggle(
                    "extras-folder",
                    extras.folder_cover,
                    |e, on| e.folder_cover = on,
                    cx,
                ),
                cx,
            ))
            .child(row(
                t(cx, "settings.extras_episode_cover"),
                None,
                toggle(
                    "extras-episode",
                    extras.episode_cover,
                    |e, on| e.episode_cover = on,
                    cx,
                ),
                cx,
            ))
            .child(row(
                t(cx, "settings.extras_sidecar"),
                Some(t(cx, "settings.extras_sidecar_body")),
                toggle(
                    "extras-details",
                    extras.metadata_sidecar,
                    |e, on| e.metadata_sidecar = on,
                    cx,
                ),
                cx,
            ))
            .when(extras.metadata_sidecar, |col| {
                col.child(row(t(cx, "settings.extras_format"), None, format, cx))
            })
            .when(extras.metadata_sidecar || extras.episode_cover, |col| {
                col.child(row(
                    t(cx, "settings.extras_subfolder"),
                    None,
                    toggle(
                        "extras-subfolder",
                        extras.metadata_subfolder,
                        |e, on| e.metadata_subfolder = on,
                        cx,
                    ),
                    cx,
                ))
            })
    }

    fn refresh_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refreshing = true;
        cx.notify();
        let api = api(cx);
        send(
            window,
            cx,
            async move { api.refresh_all_podcasts().await },
            |section: &mut Self, result, window, cx| {
                section.refreshing = false;
                match result {
                    Ok(()) => notify_done("settings.server_refresh_started", window, cx),
                    Err(e) => notify_error(e, window, cx),
                }
            },
        );
    }
}

impl Render for ServerSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = match &self.state {
            Loadable::Loading => return spinner(cx),
            Loadable::Failed(e) => return failed(e, cx),
            Loadable::Ready(state) => state.clone(),
        };
        let toggle =
            |id: &'static str, on: bool, which: fn(bool) -> Switched, cx: &mut Context<Self>| {
                Switch::new(id).checked(on).on_click(cx.listener(
                    move |section, checked: &bool, window, cx| {
                        section.switch(which(*checked), window, cx)
                    },
                ))
            };
        let search = &state.services.search;
        let search_status: SharedString = if search.reachable {
            tf(
                cx,
                "settings.server_search_ok",
                &[("ms", &search.latency_ms.unwrap_or_default())],
            )
        } else {
            tf(
                cx,
                "settings.server_search_down",
                &[("error", &search.error.clone().unwrap_or_default())],
            )
        };
        let podping = &state.services.podping;
        let podping_status: SharedString =
            match (&podping.client.last_error, podping.client.last_success_at) {
                (Some(error), _) => tf(cx, "settings.server_podping_error", &[("error", error)]),
                (None, Some(at)) => tf(
                    cx,
                    "settings.server_podping_ok",
                    &[
                        ("when", &when(at)),
                        ("count", &podping.client.feeds_refreshed),
                    ],
                ),
                _ => t(cx, "settings.server_podping_description"),
            };
        v_flex()
            .child(
                group(t(cx, "settings.server_people"), cx)
                    .child(row(
                        t(cx, "settings.server_self_service"),
                        Some(t(cx, "settings.server_self_service_description")),
                        toggle(
                            "self-service",
                            state.self_service,
                            |_| Switched::SelfService,
                            cx,
                        ),
                        cx,
                    ))
                    .child(row(
                        t(cx, "settings.server_downloads"),
                        Some(t(cx, "settings.server_downloads_description")),
                        toggle(
                            "server-downloads",
                            state.downloads,
                            |_| Switched::Downloads,
                            cx,
                        ),
                        cx,
                    ))
                    .when_some(state.feeds, |col, on| {
                        col.child(row(
                            t(cx, "settings.server_feeds"),
                            Some(t(cx, "settings.server_feeds_description")),
                            toggle("server-feeds", on, |_| Switched::Feeds, cx),
                            cx,
                        ))
                    }),
            )
            .child(
                group(t(cx, "settings.server_updates"), cx)
                    .child(row(
                        t(cx, "settings.server_podping"),
                        Some(podping_status),
                        toggle("podping", podping.enabled, Switched::Podping, cx),
                        cx,
                    ))
                    .child(row(
                        t(cx, "settings.server_search"),
                        Some(format!("{} · {search_status}", search.url).into()),
                        div()
                            .text_sm()
                            .text_color(if search.reachable {
                                cx.theme().success
                            } else {
                                cx.theme().danger
                            })
                            .child(if search.reachable {
                                t(cx, "settings.server_reachable")
                            } else {
                                t(cx, "settings.server_unreachable")
                            }),
                        cx,
                    ))
                    .child(row(
                        t(cx, "settings.server_refresh"),
                        Some(t(cx, "settings.server_refresh_description")),
                        Button::new("refresh-all")
                            .icon(Ph::ArrowsClockwise)
                            .label(t(cx, "settings.server_refresh_button"))
                            .small()
                            .outline()
                            .loading(self.refreshing)
                            .on_click(cx.listener(|section, _, window, cx| {
                                section.refresh_all(window, cx)
                            })),
                        cx,
                    )),
            )
            .children(state.extras.as_ref().map(|extras| self.extras(extras, cx)))
            .child(self.ytdlp.clone())
            .child(self.networks.clone())
            .into_any_element()
    }
}
