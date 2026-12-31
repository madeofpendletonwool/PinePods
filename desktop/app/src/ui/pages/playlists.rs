//! The account's playlists as cards. Their episodes are queries the server runs, so
//! opening one lists what it matches right now.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::Playlist;

use crate::i18n::{t, tn};
use crate::icons::Ph;
use crate::runtime;
use crate::session::Session;
use crate::ui::shell::{self, Route};
use crate::ui::{Loadable, empty, failed, page_header};

pub struct PlaylistsPage {
    playlists: Loadable<Vec<Playlist>>,
    _task: Task<()>,
}

impl PlaylistsPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let api = cx.global::<Session>().api();
        let request = runtime::spawn(async move { api.get_playlists().await });
        let _task = cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |page, cx| {
                page.playlists = match result {
                    Ok(Ok(mut playlists)) => {
                        // The account's own playlists first, then the built-in ones.
                        playlists.sort_by_key(|p| (p.is_system_playlist, p.name.to_lowercase()));
                        Loadable::Ready(playlists)
                    }
                    Ok(Err(e)) => Loadable::Failed(e.to_string().into()),
                    Err(e) => Loadable::Failed(e.to_string().into()),
                };
                cx.notify();
            })
            .ok();
        });
        Self {
            playlists: Loadable::Loading,
            _task,
        }
    }
}

/// The playlist's icon: a Phosphor name from the web app (`ph-car`), when bundled.
pub fn playlist_icon(playlist: &Playlist) -> Icon {
    named_icon(&playlist.icon_name, Ph::Playlist)
}

/// A Phosphor icon named the web app's way (`ph-car`), or `fallback` when it isn't
/// bundled.
pub fn named_icon(name: &str, fallback: Ph) -> Icon {
    let name = name.trim().trim_start_matches("ph ").trim();
    let name = name.strip_prefix("ph-").unwrap_or(name);
    if !name.is_empty() && crate::assets::exists(&format!("icons/ph/{name}.svg")) {
        Icon::empty().path(format!("icons/ph/{name}.svg"))
    } else {
        fallback.into()
    }
}

pub fn card(playlist: &Playlist, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let accent = crate::theme::accent(cx);
    let target = playlist.clone();
    let card = v_flex()
        .id(("playlist", playlist.playlist_id as u64))
        .w_full()
        .h(px(148.))
        .p_4()
        .gap_2()
        .rounded(theme.radius_lg)
        .border_1()
        .border_color(theme.border)
        .bg(theme.secondary)
        .cursor_pointer()
        .hover(|card| card.bg(theme.secondary_hover).border_color(accent))
        .on_click(move |_, window, cx| {
            shell::go(Route::Playlist(Box::new(target.clone())), window, cx)
        })
        .child(
            h_flex()
                .justify_between()
                .child(
                    div()
                        .size(px(40.))
                        .rounded(theme.radius)
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(accent.opacity(0.15))
                        .child(playlist_icon(playlist).size(px(22.)).text_color(accent)),
                )
                .child(div().text_xs().text_color(theme.muted_foreground).child(tn(
                    cx,
                    "common.episode_count",
                    playlist.episode_count,
                ))),
        )
        .child(
            div()
                .pt_1()
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .child(playlist.name.clone()),
        )
        .when(!playlist.description.is_empty(), |card| {
            card.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .line_clamp(2)
                    .child(playlist.description.clone()),
            )
        });
    crate::ui::motion::lift(
        ("playlist-lift", playlist.playlist_id as u64),
        theme.radius_lg,
        card,
    )
    .into_any_element()
}

impl Render for PlaylistsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.playlists {
            Loadable::Loading => crate::ui::skeleton::cards(6, px(240.), px(148.), cx),
            Loadable::Failed(message) => failed(message, cx),
            Loadable::Ready(playlists) if playlists.is_empty() => empty(
                Ph::Playlist,
                t(cx, "empty.playlists_title"),
                t(cx, "empty.playlists_body"),
                cx,
            ),
            Loadable::Ready(playlists) => div()
                .id("playlist-grid")
                .size_full()
                .overflow_y_scroll()
                .pb_8()
                .child(crate::ui::grid::cards(
                    playlists.iter().map(|p| card(p, cx)),
                    px(240.),
                    cx,
                ))
                .into_any_element(),
        };
        v_flex()
            .size_full()
            .px_8()
            .pt_6()
            .child(
                page_header(t(cx, "nav.playlists"), cx)
                    .child(div().flex_1())
                    .child(
                        Button::new("new-playlist")
                            .icon(Ph::Plus)
                            .label(t(cx, "playlist_edit.new"))
                            .small()
                            .primary()
                            .on_click(|_, window, cx| {
                                crate::ui::playlist_edit::open(None, window, cx)
                            }),
                    ),
            )
            .child(div().flex_1().min_h_0().child(body))
    }
}
