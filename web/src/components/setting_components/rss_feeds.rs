//! Settings: RSS feeds of the user's library, playlists and collections.

use super::ui::{copy_button, heading, item, lead_icon, say_failed, switch_row, use_account};
use crate::components::i18n::use_translation;
use crate::requests::pod_req::{call_get_collections, call_get_playlists};
use crate::requests::setting_reqs::{call_get_rss_key, call_rss_feed_status, call_toggle_rss_feeds};
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;

/// Playlists and collections shown before "Show more".
const SHOWN: usize = 5;

#[derive(Clone, PartialEq)]
struct Feed {
    icon: &'static str,
    name: String,
    /// Appended to the address of the feed with everything.
    source: String,
}

#[derive(Properties, PartialEq)]
struct FeedListProps {
    title: String,
    /// The address of the feed with everything.
    address: String,
    feeds: Vec<Feed>,
}

#[function_component(FeedList)]
fn feed_list(props: &FeedListProps) -> Html {
    let (i18n, _) = use_translation();
    let all = use_state(|| false);
    let hidden = props.feeds.len().saturating_sub(SHOWN);
    let toggle = {
        let all = all.clone();
        Callback::from(move |_: MouseEvent| all.set(!*all))
    };
    let shown = if *all { props.feeds.len() } else { SHOWN };
    html! {
        <>
            { heading(props.title.clone(), None, html! {}) }
            <div class="st-list">
                { for props.feeds.iter().take(shown).map(|feed| {
                    let address = format!("{}{}", props.address, feed.source);
                    item(
                        lead_icon(feed.icon),
                        html! { { &feed.name } },
                        html! { <span class="st-mono st-one-line" title={address.clone()}>{ &address }</span> },
                        copy_button(i18n.t("rss_feeds.copy_to_clipboard"), i18n.t("shared_links.link_copied"), address),
                    )
                }) }
            </div>
            if hidden > 0 {
                <button type="button" class="st-more" onclick={toggle}>
                    if *all {
                        { i18n.t("rss_feeds.show_less") }<i class="ph ph-caret-up"></i>
                    } else {
                        { format!("{} ({hidden})", i18n.t("rss_feeds.show_more")) }<i class="ph ph-caret-down"></i>
                    }
                </button>
            }
        </>
    }
}

#[function_component(RSSFeedSettings)]
pub fn rss_feed_settings() -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let on = use_state(|| None::<bool>);
    let busy = use_state(|| false);
    // The feeds' own key, which every address carries.
    let rss_key = use_state(String::new);
    let playlists = use_state(Vec::<Feed>::new);
    let collections = use_state(Vec::<Feed>::new);

    {
        let on = on.clone();
        use_effect_with(account.clone(), move |account| {
            if let Some((server, key, _)) = account.clone() {
                spawn_local(async move {
                    match call_rss_feed_status(server, key).await {
                        Ok(status) => on.set(Some(status)),
                        Err(e) => log::error!("Error getting RSS feed status: {e}"),
                    }
                });
            }
        });
    }
    {
        let (rss_key, playlists, collections) = (rss_key.clone(), playlists.clone(), collections.clone());
        use_effect_with((account.clone(), *on == Some(true)), move |(account, on)| {
            if let Some((server, key, user_id)) = account.clone().filter(|_| *on) {
                spawn_local(async move {
                    match call_get_rss_key(server.clone(), key.clone(), user_id).await {
                        Ok(found) => rss_key.set(found),
                        Err(e) => log::error!("Error getting RSS key: {e}"),
                    }
                    if let Ok(found) = call_get_playlists(&server, &key, user_id).await {
                        playlists.set(found.playlists.into_iter().map(|p| Feed {
                            icon: "ph-playlist",
                            name: p.name,
                            source: format!("&source=playlist&id={}", p.playlist_id),
                        }).collect());
                    }
                    if let Ok(found) = call_get_collections(&server, &key, user_id).await {
                        collections.set(found.into_iter().map(|c| Feed {
                            icon: "ph-folder",
                            name: c.name,
                            source: format!("&source=collection&id={}", c.collection_id),
                        }).collect());
                    }
                });
            }
        });
    }

    let onchange = {
        let (account, on, busy) = (account.clone(), on.clone(), busy.clone());
        let failed = i18n.t("rss_feeds.error_toggling_rss_feeds");
        Callback::from(move |wanted: bool| {
            let Some((server, key, _)) = account.clone() else { return };
            let (on, busy, failed) = (on.clone(), busy.clone(), failed.clone());
            on.set(Some(wanted));
            busy.set(true);
            spawn_local(async move {
                match call_toggle_rss_feeds(server, key).await {
                    Ok(now) => on.set(Some(now.enabled)),
                    Err(e) => {
                        on.set(Some(!wanted));
                        say_failed(&failed, e);
                    }
                }
                busy.set(false);
            });
        })
    };

    let address = account
        .as_ref()
        .filter(|_| *on == Some(true) && !rss_key.is_empty())
        .map(|(server, _, user_id)| format!("{server}/rss/{user_id}?api_key={}", *rss_key));
    let general = [
        ("ph-rss", "all_subscriptions", ""),
        ("ph-bookmark-simple", "saved", "&source=saved"),
        ("ph-queue", "queue", "&source=queue"),
        ("ph-cloud-arrow-down", "downloads", "&source=downloads"),
        ("ph-clock-counter-clockwise", "history", "&source=history"),
    ]
    .map(|(icon, name, source)| Feed { icon, name: i18n.t(&format!("rss_feeds.{name}")), source: source.to_string() });

    html! {
        <>
            { switch_row(i18n.t("rss_feeds.enable_rss_feeds"), Some(i18n.t("rss_feeds.url_includes_api_key")),
                *on == Some(true), *busy || on.is_none(), onchange) }
            if let Some(address) = address {
                <FeedList title={i18n.t("rss_feeds.general_feeds")} address={address.clone()} feeds={general.to_vec()} />
                if !playlists.is_empty() {
                    <FeedList title={i18n.t("rss_feeds.playlist_feeds")} address={address.clone()} feeds={(*playlists).clone()} />
                }
                if !collections.is_empty() {
                    <FeedList title={i18n.t("rss_feeds.collection_feeds")} {address} feeds={(*collections).clone()} />
                }
            }
        </>
    }
}
