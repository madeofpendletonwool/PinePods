//! What others can open: the account's feeds and the links to episodes it shared.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::SharedLink;
use pinepods_core::net::Connection;

use super::{group, load, note, notify_done, notify_error, row, send};
use crate::i18n::{t, tf};
use crate::icons::Ph;
use crate::session::Session;
use crate::ui::Labelled as _;
use crate::ui::request::http;

/// The feeds' names in their addresses; the first has every podcast.
const FEEDS: [(&str, &str); 5] = [
    ("", "sharing.feed_all"),
    ("saved", "nav.saved"),
    ("queue", "nav.queue"),
    ("downloads", "nav.downloads"),
    ("history", "nav.history"),
];

/// How much longer a link can be kept, in days.
const EXTEND: [(i64, &str); 3] = [
    (7, "sharing.week"),
    (30, "sharing.month"),
    (365, "sharing.year"),
];

pub struct SharingSection {
    /// `None` while feeds are off for the server.
    feed_key: Option<String>,
    links: Vec<SharedLink>,
    loaded: bool,
    _feeds: Task<()>,
    _links: Task<()>,
}

/// The address of a feed anyone with it can read.
pub fn feed_address(key: &str, source: &str, podcast: Option<i64>, cx: &App) -> String {
    let session = cx.global::<Session>();
    let server = Connection::global().public_address(session.server());
    let user = session.api().user_id();
    let mut address = format!("{server}/rss/{user}?api_key={key}");
    if !source.is_empty() {
        address += &format!("&source={source}");
    }
    if let Some(podcast) = podcast {
        address += &format!("&podcast_id={podcast}");
    }
    address
}

impl SharingSection {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let http = http(cx);
        let _feeds = load(
            cx,
            async move {
                if http.feeds_enabled().await? {
                    http.feed_key(None).await.map(Some)
                } else {
                    Ok(None)
                }
            },
            |section: &mut Self, result, _| section.feed_key = result.ok().flatten(),
        );
        let mut section = Self {
            feed_key: None,
            links: Vec::new(),
            loaded: false,
            _feeds,
            _links: Task::ready(()),
        };
        section.load_links(cx);
        section
    }

    fn load_links(&mut self, cx: &mut Context<Self>) {
        let http = http(cx);
        self._links = load(
            cx,
            async move { http.shared_links().await },
            |section: &mut Self, result, _| {
                section.links = result.unwrap_or_default();
                section.loaded = true;
            },
        );
    }

    /// Keeps a link for longer, or takes it away with `None`.
    fn change(
        &mut self,
        code: String,
        days: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let http = http(cx);
        send(
            window,
            cx,
            async move {
                match days {
                    Some(days) => http.extend_shared_link(&code, days).await.map(drop),
                    None => http.delete_shared_link(&code).await,
                }
            },
            |section: &mut Self, result, window, cx| {
                if let Err(e) = result {
                    notify_error(e, window, cx);
                }
                section.load_links(cx);
            },
        );
    }

    fn link_row(&self, i: usize, link: &SharedLink, cx: &mut Context<Self>) -> Div {
        let server = Connection::global().public_address(cx.global::<Session>().server());
        let address = format!("{server}/shared_episode/{}", link.share_code);
        let (gone, kept) = (link.share_code.clone(), link.share_code.clone());
        let page = cx.entity().downgrade();
        let expires = crate::ui::date(&link.expiration_date);
        let detail = tf(
            cx,
            "sharing.link_detail",
            &[("podcast", &link.podcast_name), ("date", &expires)],
        );
        row(
            link.episode_title.clone().into(),
            Some(detail),
            h_flex()
                .gap_1()
                .child(copy(("copy-link", i), address, cx))
                .child(
                    Button::new(("extend-link", i))
                        .label(t(cx, "sharing.extend"))
                        .ghost()
                        .small()
                        .dropdown_menu(move |menu, _, cx| {
                            EXTEND.iter().fold(menu, |menu, (days, key)| {
                                let (page, code, days) = (page.clone(), kept.clone(), *days);
                                menu.item(PopupMenuItem::new(t(cx, key)).on_click(
                                    move |_, window, cx| {
                                        page.update(cx, |section, cx| {
                                            section.change(code.clone(), Some(days), window, cx)
                                        })
                                        .ok();
                                    },
                                ))
                            })
                        }),
                )
                .child(
                    Button::new(("delete-link", i))
                        .icon(Ph::Trash)
                        .ghost()
                        .small()
                        .labelled(t(cx, "sharing.delete"))
                        .on_click(cx.listener(move |section, _, window, cx| {
                            section.change(gone.clone(), None, window, cx)
                        })),
                ),
            cx,
        )
    }
}

fn copy(id: impl Into<ElementId>, text: String, cx: &App) -> Button {
    Button::new(id)
        .icon(Ph::Copy)
        .ghost()
        .small()
        .labelled(t(cx, "sharing.copy"))
        .on_click(move |_, window, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            notify_done("common.copied", window, cx);
        })
}

impl Render for SharingSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut feeds = group(t(cx, "sharing.feeds"), cx);
        match &self.feed_key {
            Some(key) => {
                feeds = feeds.child(note(t(cx, "sharing.feeds_body"), cx));
                for (source, name) in FEEDS {
                    let address = feed_address(key, source, None, cx);
                    feeds = feeds.child(row(
                        t(cx, name),
                        None,
                        copy(SharedString::from(format!("feed-{source}")), address, cx),
                        cx,
                    ));
                }
            }
            None => feeds = feeds.child(note(t(cx, "sharing.feeds_off"), cx)),
        }
        let rows: Vec<_> = self
            .links
            .iter()
            .enumerate()
            .map(|(i, link)| self.link_row(i, link, cx))
            .collect();
        v_flex()
            .child(
                group(t(cx, "sharing.links"), cx)
                    .child(note(t(cx, "sharing.links_body"), cx))
                    .when(self.loaded && rows.is_empty(), |col| {
                        col.child(note(t(cx, "sharing.links_none"), cx))
                    })
                    .children(rows),
            )
            .child(feeds)
    }
}
