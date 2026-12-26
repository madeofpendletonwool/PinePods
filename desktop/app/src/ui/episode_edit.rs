//! Correcting an episode's own details, and looking for its ads.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::Episode;
use pinepods_core::api::admin::{AiFeatures, EpisodeDetails, EpisodeEdit};

use crate::i18n::t;
use crate::icons::Ph;
use crate::ui::form::{self, Field};
use crate::ui::request::{ask, http, notify_done};
use crate::ui::shell::reload_page;

/// What the server's AI can do; empty until asked, and while AI is off.
#[derive(Default)]
struct Ai(AiFeatures);

impl Global for Ai {}

/// Asks what the server's AI can do, for the menus.
pub fn refresh_ai(cx: &mut App) {
    let http = http(cx);
    let request = crate::runtime::spawn(async move { http.ai_features().await });
    cx.spawn(async move |cx| {
        if let Ok(Ok(features)) = request.await {
            cx.update(|cx| cx.set_global(Ai(features)));
        }
    })
    .detach();
}

pub fn ai(cx: &App) -> AiFeatures {
    cx.try_global::<Ai>()
        .map(|ai| ai.0)
        .filter(|ai| ai.enabled)
        .unwrap_or_default()
}

/// Read from a folder on the server; only these can be edited.
pub fn is_local(episode: &Episode) -> bool {
    episode.episode_url.starts_with("local://")
}

/// Whether there's anything for [`menu_items`] to offer.
pub fn has_items(episode: &Episode, cx: &App) -> bool {
    !episode.is_youtube && (is_local(episode) || ai(cx).ad_removal_ready)
}

/// The entries for changing an episode, for its ⋯ menus.
pub fn menu_items(menu: PopupMenu, episode: &Episode, cx: &App) -> PopupMenu {
    if episode.is_youtube {
        return menu;
    }
    let (id, on_server) = (episode.episode_id, episode.downloaded);
    menu.when(is_local(episode), |menu| {
        menu.item(
            PopupMenuItem::new(t(cx, "episode.edit"))
                .icon(Ph::PencilSimple)
                .on_click(move |_, window, cx| edit(id, window, cx)),
        )
    })
    .when(ai(cx).ad_removal_ready, |menu| {
        menu.item(
            PopupMenuItem::new(t(cx, "episode.find_ads"))
                .icon(Ph::Sparkle)
                .on_click(move |_, window, cx| find_ads(id, on_server, window, cx)),
        )
    })
}

fn edit(id: i64, window: &mut Window, cx: &mut App) {
    let http = http(cx);
    ask(
        window,
        cx,
        async move { http.episode_details(id).await },
        move |details, window, cx| open(id, details, window, cx),
    );
}

fn open(id: i64, before: EpisodeDetails, window: &mut Window, cx: &mut App) {
    let fields = vec![
        Field::new(t(cx, "episode.edit_title"), &before.title),
        Field::new(t(cx, "episode.edit_date"), &before.pub_date)
            .help(t(cx, "episode.edit_date_help")),
        Field::new(t(cx, "episode.edit_artwork"), &before.artwork_url),
        Field::new(t(cx, "podcast.description"), &before.description).text(),
    ];
    let note = if before.edited.is_empty() {
        t(cx, "episode.edit_note")
    } else {
        t(cx, "episode.edited_note")
    };
    let follow: Option<form::Extra> = (!before.edited.is_empty()).then(|| {
        (
            t(cx, "episode.reset"),
            std::rc::Rc::new(move |window: &mut Window, cx: &mut App| reset(id, window, cx)) as _,
        )
    });
    form::open(
        t(cx, "episode.edit"),
        Some(note),
        fields,
        follow,
        window,
        cx,
        move |values, window, cx| {
            let edit = changes(&before, values);
            if edit == EpisodeEdit::default() {
                return;
            }
            let http = http(cx);
            ask(
                window,
                cx,
                async move { http.edit_episode(id, &edit).await },
                |(), window, cx| {
                    notify_done("podcast.saved", window, cx);
                    reload_page(cx);
                },
            );
        },
    );
}

/// Only what changed: the server stops following the feed for edited details.
fn changes(before: &EpisodeDetails, values: Vec<String>) -> EpisodeEdit {
    let mut values = values.into_iter();
    let mut changed = |old: &str| values.next().filter(|new| new != old.trim());
    EpisodeEdit {
        title: changed(&before.title).filter(|title| !title.is_empty()),
        pub_date: changed(&before.pub_date).filter(|date| !date.is_empty()),
        artwork_url: changed(&before.artwork_url),
        description: changed(&before.description),
    }
}

/// Goes back to what the feed says.
fn reset(id: i64, window: &mut Window, cx: &mut App) {
    let http = http(cx);
    ask(
        window,
        cx,
        async move { http.reset_episode(id).await },
        |(), window, cx| {
            notify_done("podcast.saved", window, cx);
            reload_page(cx);
        },
    );
}

fn find_ads(id: i64, on_server: bool, window: &mut Window, cx: &mut App) {
    if on_server {
        return start(id, false, window, cx);
    }
    window.open_dialog(cx, move |dialog, _, cx| {
        let choose = |name: &'static str, key: &str, download: bool| {
            Button::new(name)
                .label(t(cx, key))
                .on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    start(id, download, window, cx)
                })
        };
        dialog.title(t(cx, "episode.find_ads")).w(px(460.)).child(
            v_flex()
                .gap_4()
                .child(div().text_sm().child(t(cx, "episode.find_ads_body")))
                .child(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .child(choose("find-ads-stream", "episode.find_ads_anyway", false).ghost())
                        .child(
                            choose("find-ads-download", "episode.find_ads_download", true)
                                .primary(),
                        ),
                ),
        )
    });
}

fn start(id: i64, download_first: bool, window: &mut Window, cx: &mut App) {
    let http = http(cx);
    ask(
        window,
        cx,
        async move { http.find_ads(id, download_first).await },
        move |(), window, cx| {
            let key = if download_first {
                "episode.find_ads_downloading"
            } else {
                "episode.find_ads_started"
            };
            notify_done(key, window, cx)
        },
    );
}

#[cfg(test)]
mod tests {
    use super::{EpisodeDetails, EpisodeEdit, changes};

    #[test]
    fn sends_only_what_changed() {
        let before = EpisodeDetails {
            title: "One".into(),
            description: "About one".into(),
            pub_date: "2026-01-01".into(),
            ..Default::default()
        };
        let values = |title: &str, date: &str| {
            vec![title.into(), date.into(), String::new(), "About one".into()]
        };
        assert_eq!(
            changes(&before, values("One", "2026-01-01")),
            EpisodeEdit::default()
        );
        // An empty title or date isn't one.
        assert_eq!(changes(&before, values("", "")), EpisodeEdit::default());
        assert_eq!(
            changes(&before, values("Two", "2026-01-01"))
                .title
                .as_deref(),
            Some("Two")
        );
    }
}
