//! The pages of the menu, which of them the user wants and in what order, and the top bar's
//! shortcut.

use crate::components::ask::use_ask_ready;
use crate::components::context::{use_server_features, EpisodeStatusState, UIState};
use crate::components::i18n::use_translation;
use crate::components::labels::{creds, refresh_inbox_count, use_signed_in, LabelState};
use crate::pages::routes::Route;
use crate::requests::navigation_req::{call_get_navigation, MenuPage, Navigation};
use serde::{Deserialize, Serialize};
use wasm_bindgen_futures::spawn_local;
use web_sys::MouseEvent;
use yew::prelude::*;
use yew_router::prelude::Link;
use yewdux::prelude::*;

pub const QUEUE: &str = "queue";
pub const INBOX: &str = "inbox";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Section {
    Listen,
    Library,
    Explore,
}

impl Section {
    pub fn label_key(self) -> &'static str {
        match self {
            Section::Listen => "app_drawer.section_listen",
            Section::Library => "app_drawer.section_library",
            Section::Explore => "app_drawer.section_explore",
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct NavPage {
    /// Stored on the server, so it can't change.
    pub id: &'static str,
    pub icon: &'static str,
    pub label_key: &'static str,
    pub route: Route,
    pub section: Section,
    /// Whether it's in the menu until the user says otherwise.
    pub shown: bool,
}

const fn page(id: &'static str, icon: &'static str, label_key: &'static str, route: Route, section: Section) -> NavPage {
    NavPage { id, icon, label_key, route, section, shown: true }
}

/// Every page the menu can have, in the default order.
pub const PAGES: &[NavPage] = &[
    page("home", "ph-house", "navigation.home", Route::Home, Section::Listen),
    page("feed", "ph-bell-ringing", "app_drawer.feed", Route::Feed, Section::Listen),
    page(INBOX, "ph-tray", "app_drawer.inbox", Route::Inbox, Section::Listen),
    NavPage { id: QUEUE, icon: "ph-queue", label_key: "app_drawer.queue", route: Route::Queue, section: Section::Listen, shown: false },
    page("collections", "ph-bookmark-simple", "navigation.collections", Route::Collections, Section::Listen),
    page("playlists", "ph-list-checks", "navigation.playlists", Route::Playlists, Section::Listen),
    page("notes", "ph-note-pencil", "app_drawer.notes", Route::Notes, Section::Listen),
    page("history", "ph-clock-counter-clockwise", "navigation.history", Route::PodHistory, Section::Listen),
    page("downloads", "ph-cloud-arrow-down", "app_drawer.server_downloads", Route::Downloads, Section::Listen),
    page("local_downloads", "ph-folder-open", "app_drawer.local_downloads", Route::LocalDownloads, Section::Listen),
    page("podcasts", "ph-microphone-stage", "navigation.podcasts", Route::Podcasts, Section::Library),
    page("people_subs", "ph-user", "app_drawer.subscribed_people", Route::SubscribedPeople, Section::Library),
    page("search", "ph-magnifying-glass", "navigation.search", Route::Search, Section::Library),
    page("ask", "ph-chats-circle", "ask.title", Route::Ask, Section::Library),
    page("discover", "ph-compass", "app_drawer.discover", Route::Discover, Section::Explore),
];

/// Pages the menu always has a link to, so only the shortcut can be set to them.
const SHORTCUT_ONLY: &[NavPage] = &[
    page("user_stats", "ph-chart-bar", "navigation.stats", Route::UserStats, Section::Listen),
    page("settings", "ph-gear", "app_drawer.settings", Route::Settings, Section::Listen),
];

pub fn shortcut_pages() -> impl Iterator<Item = &'static NavPage> {
    PAGES.iter().chain(SHORTCUT_ONLY)
}

/// Every page in the user's order, and whether it's shown. A page the saved menu doesn't know goes
/// where it is by default: after the page before it.
pub fn arrange(menu: &[MenuPage]) -> Vec<(&'static NavPage, bool)> {
    let mut pages: Vec<(&NavPage, bool)> = Vec::with_capacity(PAGES.len());
    for saved in menu {
        if let Some(page) = PAGES.iter().find(|p| p.id == saved.page) {
            if !pages.iter().any(|(p, _)| p.id == page.id) {
                pages.push((page, saved.shown));
            }
        }
    }
    for (i, page) in PAGES.iter().enumerate() {
        if pages.iter().any(|(p, _)| p.id == page.id) {
            continue;
        }
        let before = i.checked_sub(1).map(|i| PAGES[i].id);
        let at = pages.iter().position(|(p, _)| Some(p.id) == before).map_or(0, |i| i + 1);
        pages.insert(at, (page, page.shown));
    }
    pages
}

/// Whether the pages of each section are still together. Headings only make sense then.
pub fn in_sections(pages: &[&NavPage]) -> bool {
    let mut sections: Vec<Section> = pages.iter().map(|p| p.section).collect();
    sections.dedup();
    sections.iter().enumerate().all(|(i, s)| !sections[..i].contains(s))
}

/// Tells which pages there are here: some need a feature of the server, or the desktop app.
#[hook]
pub fn use_page_available() -> impl Fn(&NavPage) -> bool {
    let ask = use_ask_ready();
    let search = use_server_features().search;
    move |page: &NavPage| match page.id {
        "ask" => ask,
        "discover" => search,
        "local_downloads" => crate::desktop::is_desktop(),
        _ => true,
    }
}

const STORAGE_KEY: &str = "navigation";

#[derive(Clone, Default, PartialEq, Store, Serialize, Deserialize)]
pub struct NavState {
    /// The server and user this is of.
    account: Option<(String, i32)>,
    pub navigation: Navigation,
}

/// Shows a navigation, and keeps it in the browser so the next visit starts with it.
pub fn show(account: (String, i32), navigation: Navigation) {
    let state = NavState { account: Some(account), navigation };
    if let (Some(storage), Ok(json)) = (storage(), serde_json::to_string(&state)) {
        let _ = storage.set_item(STORAGE_KEY, &json);
    }
    Dispatch::<NavState>::global().set(state);
}

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok()?
}

/// The signed-in user's navigation: at first the one from the last visit, then the server's.
#[hook]
pub fn use_navigation() -> Navigation {
    let signed_in = use_signed_in();
    let state = use_selector(|s: &NavState| s.clone());
    use_effect_with(signed_in.clone(), |signed_in| {
        let Some(account) = (**signed_in).clone() else { return };
        if Dispatch::<NavState>::global().get().account.as_ref() == Some(&account) {
            return;
        }
        let last = storage()
            .and_then(|s| s.get_item(STORAGE_KEY).ok().flatten())
            .and_then(|json| serde_json::from_str::<NavState>(&json).ok())
            .filter(|s| s.account.as_ref() == Some(&account))
            .unwrap_or_else(|| NavState { account: Some(account.clone()), ..Default::default() });
        Dispatch::<NavState>::global().set(last.clone());
        let Some((server, key, _)) = creds() else { return };
        spawn_local(async move {
            if let Ok(navigation) = call_get_navigation(&server, &key).await {
                // Unless another account or a change came in between.
                if *Dispatch::<NavState>::global().get() == last {
                    show(account, navigation);
                }
            }
        });
    });
    if state.account == *signed_in { state.navigation.clone() } else { Navigation::default() }
}

fn badge(count: i64) -> Html {
    match count {
        ..=0 => html! {},
        n => html! { <span class="topbar-queue-badge">{ if n > 99 { "99+".to_string() } else { n.to_string() } }</span> },
    }
}

/// The top bar's shortcut: the queue panel, or a link to the page chosen in its place.
#[function_component(TopbarShortcut)]
pub fn topbar_shortcut() -> Html {
    let (i18n, _) = use_translation();
    let navigation = use_navigation();
    let available = use_page_available();
    let queued = use_selector(|s: &EpisodeStatusState| s.queued_episodes.as_ref().map_or(0, |q| q.episodes.len()));
    let inbox = use_selector(|s: &LabelState| s.inbox_count);
    let page = navigation.shortcut.as_deref().filter(|id| *id != QUEUE);
    let page = page.and_then(|id| shortcut_pages().find(|p| p.id == id)).filter(|p| available(p));

    let shows_inbox = page.is_some_and(|p| p.id == INBOX);
    use_effect_with(shows_inbox, |shows_inbox| {
        if *shows_inbox {
            refresh_inbox_count();
        }
    });

    let Some(page) = page else {
        let onclick = Callback::from(|_: MouseEvent| {
            Dispatch::<UIState>::global().reduce_mut(|s| s.queue_panel_open = !s.queue_panel_open);
        });
        let label = i18n.t("app_drawer.queue");
        return html! {
            <button type="button" class="iconbtn topbar-queue-btn" {onclick} title={label.clone()} aria-label={label}>
                <i class="ph ph-queue"></i>
                { badge(*queued as i64) }
            </button>
        };
    };
    html! {
        // Keyed, so a changed shortcut gets a new link.
        <span key={page.id} class="topbar-shortcut" title={i18n.t(page.label_key)}>
            <Link<Route> to={page.route.clone()} classes="iconbtn">
                <i class={classes!("ph", page.icon)} aria-hidden="true"></i>
                <span class="sr-only">{ i18n.t(page.label_key) }</span>
                if shows_inbox { { badge(inbox.unwrap_or(0)) } }
            </Link<Route>>
        </span>
    }
}
