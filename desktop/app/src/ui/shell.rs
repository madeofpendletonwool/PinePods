//! The signed-in window: title bar, sidebar, the current page and the player bar.

use crate::ui::Labelled as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::sidebar::SidebarToggleButton;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, TitleBar, h_flex, v_flex,
};
use gpui_kit::*;
use pinepods_core::api::{Collection, Episode, Playlist, Podcast};
use std::time::Duration;

use crate::i18n::t;
use crate::icons::Ph;
use crate::settings::Settings;
use crate::ui::actions::{
    self, CloseNowPlaying, GoBack, SkipBack, SkipForward, ToggleNowPlaying, TogglePlay,
};
use crate::ui::now_playing::NowPlaying;
use crate::ui::pages::{
    CollectionsPage, DownloadsPage, EpisodePage, EpisodesPage, HomePage, NotesPage, PersonPage,
    PlaylistsPage, PodcastsPage, SearchPage, SettingsPage, Source, StatsPage,
};
use crate::ui::player::Player;
use crate::ui::player_bar::PlayerBar;
use crate::ui::sidebar::{Entry, Sidebar};

#[derive(Debug, Clone)]
pub enum Route {
    Home,
    Feed,
    Podcasts,
    Podcast(Box<Podcast>),
    Episode(Box<Episode>),
    Search,
    Playlists,
    Playlist(Box<Playlist>),
    Collections,
    Collection(Box<Collection>),
    Person(i64),
    Inbox,
    Notes,
    Queue,
    Saved,
    History,
    Downloads,
    Settings,
    Stats,
}

impl PartialEq for Route {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Route::Podcast(a), Route::Podcast(b)) => a.podcastid == b.podcastid,
            (Route::Episode(a), Route::Episode(b)) => a.key() == b.key(),
            (Route::Playlist(a), Route::Playlist(b)) => a.playlist_id == b.playlist_id,
            (Route::Collection(a), Route::Collection(b)) => a.collection_id == b.collection_id,
            (Route::Person(a), Route::Person(b)) => a == b,
            (a, b) => std::mem::discriminant(a) == std::mem::discriminant(b),
        }
    }
}

impl Route {
    /// The name a sidebar page is saved and opened by (`PINEPODS_PAGE`).
    pub fn name(&self) -> Option<&'static str> {
        Some(match self {
            Route::Home => "home",
            Route::Search => "search",
            Route::Feed => "feed",
            Route::Podcasts => "podcasts",
            Route::Playlists => "playlists",
            Route::Collections => "collections",
            Route::Inbox => "inbox",
            Route::Notes => "notes",
            Route::Queue => "queue",
            Route::Saved => "saved",
            Route::History => "history",
            Route::Downloads => "downloads",
            Route::Settings => "settings",
            Route::Stats => "stats",
            Route::Podcast(_)
            | Route::Episode(_)
            | Route::Playlist(_)
            | Route::Collection(_)
            | Route::Person(_) => return None,
        })
    }

    pub fn from_name(name: &str) -> Option<Route> {
        let name = name.to_lowercase();
        NAV.iter()
            .map(|(route, _, _)| route())
            .chain([Route::Stats, Route::Settings])
            .find(|route| route.name() == Some(name.as_str()))
    }

    /// A page of its own in the sidebar, not one opened from another.
    fn in_sidebar(&self) -> bool {
        !matches!(
            self,
            Route::Podcast(_)
                | Route::Episode(_)
                | Route::Playlist(_)
                | Route::Collection(_)
                | Route::Person(_)
        )
    }
}

/// A sidebar entry: route, icon, label key.
type NavEntry = (fn() -> Route, Ph, &'static str);

const NAV: &[NavEntry] = &[
    (|| Route::Home, Ph::House, "nav.home"),
    (|| Route::Search, Ph::MagnifyingGlass, "nav.search"),
    (|| Route::Feed, Ph::Rss, "nav.feed"),
    (|| Route::Inbox, Ph::Tray, "nav.inbox"),
    (|| Route::Podcasts, Ph::MicrophoneStage, "nav.podcasts"),
    (|| Route::Playlists, Ph::Playlist, "nav.playlists"),
    (|| Route::Collections, Ph::FolderSimple, "collections.title"),
    (|| Route::Queue, Ph::Queue, "nav.queue"),
    (|| Route::Saved, Ph::BookmarkSimple, "nav.saved"),
    (|| Route::History, Ph::ClockCounterClockwise, "nav.history"),
    (|| Route::Downloads, Ph::DownloadSimple, "nav.downloads"),
    (|| Route::Notes, Ph::NotePencil, "nav.notes"),
];

/// The sidebar's pages and their label keys, in order.
pub fn nav_pages() -> Vec<(Route, &'static str)> {
    NAV.iter().map(|(route, _, key)| (route(), *key)).collect()
}

/// The signed-in window's shell, so any view can navigate.
struct CurrentShell(WeakEntity<Shell>);

/// The shell, while the window is open and signed in.
pub fn current(cx: &App) -> Option<WeakEntity<Shell>> {
    cx.try_global::<CurrentShell>().map(|s| s.0.clone())
}

impl Global for CurrentShell {}

/// Changes when episodes changed behind the open page's back, so it loads again.
#[derive(Default)]
pub struct LibraryChanged;

impl Global for LibraryChanged {}

pub fn reload_page(cx: &mut App) {
    cx.set_global(LibraryChanged);
    inbox_changed(cx);
}

/// Counts the inbox again; most things done to an episode take it out.
pub fn inbox_changed(cx: &mut App) {
    if let Some(shell) = current(cx) {
        cx.defer(move |cx| {
            shell.update(cx, |shell, cx| shell.count_inbox(cx)).ok();
        });
    }
}

/// Opens `route` in the window's shell.
pub fn go(route: Route, window: &mut Window, cx: &mut App) {
    if let Some(shell) = cx.try_global::<CurrentShell>().map(|s| s.0.clone()) {
        shell
            .update(cx, |shell, cx| shell.navigate(route, window, cx))
            .ok();
    }
}

/// Opens `route` once `request` answers, unless the window moved to another page in
/// the meantime: a slow answer shouldn't yank the person away from where they went.
pub fn go_when_ready<T: 'static>(
    request: impl std::future::Future<Output = anyhow::Result<T>> + 'static,
    route: impl FnOnce(T) -> Option<Route> + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let asked_at = navigations(cx);
    window
        .spawn(cx, async move |cx| {
            let Ok(answer) = request.await else { return };
            cx.update(|window, cx| {
                if navigations(cx) != asked_at {
                    return;
                }
                if let Some(route) = route(answer) {
                    go(route, window, cx);
                }
            })
            .ok();
        })
        .detach();
}

/// How many times the shell has changed page; 0 without a shell.
fn navigations(cx: &App) -> usize {
    current(cx)
        .and_then(|shell| shell.upgrade())
        .map_or(0, |shell| shell.read(cx).shown)
}

/// Opens a podcast's page when only its id is known, as from an episode.
pub fn go_to_podcast(podcast_id: i64, window: &mut Window, cx: &mut App) {
    let api = cx.global::<crate::session::Session>().api();
    let request = crate::runtime::spawn(async move { api.get_podcasts().await });
    go_when_ready(
        request,
        move |podcasts| {
            let podcast = podcasts
                .ok()?
                .into_iter()
                .find(|p| p.podcastid == podcast_id)?;
            Some(Route::Podcast(Box::new(podcast)))
        },
        window,
        cx,
    );
}

/// The first page: the one `PINEPODS_PAGE` names (`queue`, `search`, …, for
/// development and screenshots), else the one chosen in Settings, else the one open
/// last time, else Home.
fn start_route(cx: &App) -> Route {
    if let Ok(page) = std::env::var("PINEPODS_PAGE") {
        return dev_start_route(&page);
    }
    cx.global::<Settings>()
        .start_page
        .clone()
        .or_else(|| crate::platform::window_state::last_page(cx))
        .and_then(|page| Route::from_name(&page))
        .unwrap_or(Route::Home)
}

/// The sidebar page `PINEPODS_PAGE` starts on. A podcast, episode and the like open
/// over the sidebar page they belong to, so the sidebar shows where they came from.
fn dev_start_route(page: &str) -> Route {
    Route::from_name(page).unwrap_or(match page {
        "podcast" | "person" => Route::Podcasts,
        "episode" => Route::Feed,
        "playlist" => Route::Playlists,
        "collection" => Route::Collections,
        _ => Route::Home,
    })
}

/// `PINEPODS_PAGE=episode`, `podcast` or `playlist` opens the first one there is, and
/// `now-playing` loads the first unfinished episode (muted, then paused) and opens the
/// Now Playing view. For development and screenshots.
fn dev_open(window: &mut Window, cx: &mut App) {
    let Ok(page) = std::env::var("PINEPODS_PAGE") else {
        return;
    };
    if page == "now-playing" {
        dev_now_playing(window, cx);
        return;
    }
    let api = cx.global::<crate::session::Session>().api();
    let request = crate::runtime::spawn(async move {
        Some(match page.as_str() {
            "episode" => Route::Episode(Box::new(match dev_episode() {
                Some(key) => api.get_episode_metadata(key).await.ok()?,
                None => api.get_recent_episodes().await.ok()?.into_iter().next()?,
            })),
            "podcast" => {
                Route::Podcast(Box::new(api.get_podcasts().await.ok()?.into_iter().next()?))
            }
            "playlist" => Route::Playlist(Box::new(
                api.get_playlists().await.ok()?.into_iter().next()?,
            )),
            // The first collection you made, else the default one.
            "person" => Route::Person(
                std::env::var("PINEPODS_DEV_PERSON")
                    .ok()
                    .and_then(|id| id.parse().ok())
                    .unwrap_or(1),
            ),
            "collection" => Route::Collection(Box::new(
                api.get_collections()
                    .await
                    .ok()?
                    .into_iter()
                    .max_by_key(|c| !c.is_default)?,
            )),
            page => {
                std::env::var_os("PINEPODS_DEV_DIALOG")?;
                Route::from_name(page)?
            }
        })
    });
    window
        .spawn(cx, async move |cx| {
            if let Ok(Some(route)) = request.await {
                cx.update(|window, cx| {
                    go(route.clone(), window, cx);
                    dev_dialog(&route, window, cx);
                })
                .ok();
            }
        })
        .detach();
}

/// `PINEPODS_DEV_EPISODE=<id>` picks the episode `PINEPODS_PAGE=episode` and
/// `now-playing` open.
fn dev_episode() -> Option<pinepods_core::api::EpisodeKey> {
    let id = std::env::var("PINEPODS_DEV_EPISODE").ok()?.parse().ok()?;
    Some(pinepods_core::api::EpisodeKey {
        episode_id: id,
        is_youtube: false,
    })
}

/// `PINEPODS_DEV_DIALOG` opens a dialog over the page `PINEPODS_PAGE` opened:
/// `collections` (on an episode) or `rename-collection` (on a collection).
fn dev_dialog(route: &Route, window: &mut Window, cx: &mut App) {
    let Ok(dialog) = std::env::var("PINEPODS_DEV_DIALOG") else {
        return;
    };
    match (dialog.as_str(), route) {
        ("collections", Route::Episode(episode)) => {
            crate::ui::collections::pick(episode.key(), None, window, cx)
        }
        ("podcast-settings", Route::Podcast(podcast)) => {
            crate::ui::podcast_settings::open((**podcast).clone(), window, cx)
        }
        ("playlist", Route::Playlist(playlist)) => {
            crate::ui::playlist_edit::open(Some((**playlist).clone()), window, cx)
        }
        ("playlist", _) => crate::ui::playlist_edit::open(None, window, cx),
        ("podcast-edit", Route::Podcast(podcast)) => {
            crate::ui::podcast_menu::edit((**podcast).clone(), window, cx)
        }
        ("rewind", _) => {
            crate::ui::rewind::open(chrono::Local::now().format("%Y").to_string(), window, cx)
        }
        ("add-link", _) => {
            crate::ui::add_link::open(std::env::var("PINEPODS_DEV_LINK").ok(), window, cx)
        }
        ("rename-collection", Route::Collection(collection)) => crate::ui::collections::edit(
            Some((**collection).clone()),
            std::rc::Rc::new(|_, _, _| {}),
            window,
            cx,
        ),
        _ => {}
    }
}

fn dev_now_playing(window: &mut Window, cx: &mut App) {
    let api = cx.global::<crate::session::Session>().api();
    let request = crate::runtime::spawn(async move {
        if let Some(key) = dev_episode() {
            return api.get_episode_metadata(key).await.ok();
        }
        let home = api.get_home_overview().await.ok()?;
        home.in_progress_episodes
            .into_iter()
            .chain(home.recent_episodes)
            .next()
    });
    window
        .spawn(cx, async move |cx| {
            let Ok(Some(episode)) = request.await else {
                return;
            };
            cx.update(|_, cx| {
                let playback = cx.global::<crate::session::Session>().playback();
                let _ = playback.set_volume(0.0);
                let _ = playback.play_episode(episode);
            })
            .ok();
            cx.background_executor().timer(Duration::from_secs(4)).await;
            cx.update(|window, cx| {
                let _ = cx.global::<crate::session::Session>().playback().pause();
                window.dispatch_action(Box::new(ToggleNowPlaying), cx);
            })
            .ok();
        })
        .detach();
}

pub enum ShellEvent {
    /// Signed out; `switch_server` leaves the sign-in screen's server empty.
    SignedOut { switch_server: bool },
}

impl EventEmitter<ShellEvent> for Shell {}

pub struct Shell {
    route: Route,
    back: Vec<Route>,
    page: AnyView,
    player: Entity<Player>,
    player_bar: Entity<PlayerBar>,
    now_playing: Entity<NowPlaying>,
    overlay: Overlay,
    /// Counts page changes, to replay the page's entrance.
    shown: usize,
    /// The sidebar was opened by hand in a narrow window.
    open_when_narrow: bool,
    /// Episodes waiting in the inbox.
    inbox: i64,
    _inbox: Task<()>,
    focus: FocusHandle,
}

/// Whether the Now Playing view is up, and which way it's moving.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Overlay {
    Hidden,
    /// Sliding in, then staying; the number restarts the animation each time.
    Open(usize),
    Closing(usize),
}

/// Below this width the sidebar folds to icons by itself.
pub const NARROW_WINDOW: Pixels = px(1080.);

const OVERLAY_IN: Duration = Duration::from_millis(320);
const OVERLAY_OUT: Duration = Duration::from_millis(200);

impl Shell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let player = cx.new(Player::new);
        crate::ui::devices::Devices::start(window, cx);
        crate::ui::activity::ActivityPanel::start(cx);
        crate::ui::episode_edit::refresh_ai(cx);
        let player_bar = cx.new(|cx| PlayerBar::new(player.clone(), window, cx));
        let now_playing = cx.new(|cx| NowPlaying::new(player.clone(), window, cx));
        cx.observe(&now_playing, |_, _, cx| cx.notify()).detach();
        // Nothing to show once playback stops.
        cx.observe(&player, |shell: &mut Shell, player, cx| {
            if player.read(cx).state().current_episode.is_none() && shell.overlay != Overlay::Hidden
            {
                shell.overlay = Overlay::Hidden;
                cx.notify();
            }
        })
        .detach();
        // Without the server, open on what still works.
        let route = if crate::offline::is_offline(cx) {
            Route::Downloads
        } else {
            start_route(cx)
        };
        let page = Self::build(&route, cx.entity().downgrade(), player.clone(), window, cx);
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        cx.set_global(CurrentShell(cx.entity().downgrade()));
        dev_open(window, cx);
        let mut shell = Self {
            route,
            back: Vec::new(),
            page,
            player,
            player_bar,
            now_playing,
            overlay: Overlay::Hidden,
            shown: 0,
            open_when_narrow: false,
            inbox: 0,
            _inbox: Task::ready(()),
            focus,
        };
        shell.count_inbox(cx);
        crate::ui::labels::load(cx);
        shell
    }

    pub(crate) fn toggle_now_playing(
        &mut self,
        _: &ToggleNowPlaying,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.overlay {
            Overlay::Open(_) => self.close_now_playing(&CloseNowPlaying, window, cx),
            _ => {
                if self.player.read(cx).state().current_episode.is_none() {
                    return;
                }
                let n = match self.overlay {
                    Overlay::Closing(n) => n + 1,
                    _ => 0,
                };
                self.overlay = Overlay::Open(n);
                self.now_playing
                    .update(cx, |view, cx| view.set_open(true, window, cx));
                cx.notify();
            }
        }
    }

    fn close_now_playing(
        &mut self,
        _: &CloseNowPlaying,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Overlay::Open(n) = self.overlay else {
            return;
        };
        // Escape leaves a full-screen picture first.
        if self.now_playing.read(cx).is_full() {
            self.now_playing
                .update(cx, |view, cx| view.leave_full(window, cx));
            return;
        }
        self.now_playing
            .update(cx, |view, cx| view.set_open(false, window, cx));
        self.overlay = Overlay::Closing(n + 1);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(OVERLAY_OUT).await;
            this.update(cx, |shell, cx| {
                if shell.overlay == Overlay::Closing(n + 1) {
                    shell.overlay = Overlay::Hidden;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn overlay(&self) -> Option<AnyElement> {
        let (n, opening) = match self.overlay {
            Overlay::Hidden => return None,
            Overlay::Open(n) => (n, true),
            Overlay::Closing(n) => (n, false),
        };
        let panel = div()
            .absolute()
            .inset_0()
            .occlude()
            .child(self.now_playing.clone());
        Some(if opening {
            panel
                .with_animation(
                    ("now-playing-in", n),
                    Animation::new(OVERLAY_IN).with_easing(ease_out_quint()),
                    |panel, delta| panel.top(px(48. * (1. - delta))).opacity(delta),
                )
                .into_any_element()
        } else {
            panel
                .with_animation(
                    ("now-playing-out", n),
                    Animation::new(OVERLAY_OUT).with_easing(ease_in_out),
                    |panel, delta| panel.top(px(48. * delta)).opacity(1. - delta),
                )
                .into_any_element()
        })
    }

    fn build(
        route: &Route,
        shell: WeakEntity<Shell>,
        player: Entity<Player>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyView {
        match route {
            Route::Home => cx.new(|cx| HomePage::new(shell, player, cx)).into(),
            Route::Podcasts => cx.new(|cx| PodcastsPage::new(shell, window, cx)).into(),
            Route::Settings => cx.new(|cx| SettingsPage::new(shell, window, cx)).into(),
            Route::Stats => cx.new(StatsPage::new).into(),
            Route::Feed => cx
                .new(|cx| EpisodesPage::new(Source::Feed, player, cx))
                .into(),
            Route::Queue => cx
                .new(|cx| EpisodesPage::new(Source::Queue, player, cx))
                .into(),
            Route::Saved => cx
                .new(|cx| EpisodesPage::new(Source::Saved, player, cx))
                .into(),
            Route::History => cx
                .new(|cx| EpisodesPage::new(Source::History, player, cx))
                .into(),
            Route::Downloads => cx.new(|cx| DownloadsPage::new(player, cx)).into(),
            Route::Search => cx.new(|cx| SearchPage::new(window, cx)).into(),
            Route::Inbox => cx
                .new(|cx| EpisodesPage::new(Source::Inbox, player, cx))
                .into(),
            Route::Notes => cx.new(|cx| NotesPage::new(window, cx)).into(),
            Route::Playlists => cx.new(PlaylistsPage::new).into(),
            Route::Collections => cx.new(CollectionsPage::new).into(),
            Route::Person(id) => cx.new(|cx| PersonPage::new(*id, player, cx)).into(),
            Route::Collection(collection) => cx
                .new(|cx| EpisodesPage::new(Source::Collection(collection.clone()), player, cx))
                .into(),
            Route::Playlist(playlist) => cx
                .new(|cx| EpisodesPage::new(Source::Playlist(playlist.clone()), player, cx))
                .into(),
            Route::Episode(episode) => cx
                .new(|cx| EpisodePage::new((**episode).clone(), player, cx))
                .into(),
            Route::Podcast(podcast) => cx
                .new(|cx| EpisodesPage::new(Source::Podcast(podcast.clone()), player, cx))
                .into(),
        }
    }

    pub fn navigate(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        if route == self.route {
            return;
        }
        let previous = std::mem::replace(&mut self.route, route);
        self.back.push(previous);
        if self.back.len() > 50 {
            self.back.remove(0);
        }
        self.show(window, cx);
    }

    pub(crate) fn go_back(&mut self, _: &GoBack, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(route) = self.back.pop() {
            self.route = route;
            self.show(window, cx);
        }
    }

    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.shown += 1;
        crate::platform::window_state::remember_page(self.nav().name(), cx);
        self.page = Self::build(
            &self.route,
            cx.entity().downgrade(),
            self.player.clone(),
            window,
            cx,
        );
        cx.notify();
    }

    /// The sidebar entry to highlight: the page itself, or for a podcast, episode or
    /// playlist, the sidebar page it was opened from.
    fn nav(&self) -> Route {
        if self.route.in_sidebar() {
            return self.route.clone();
        }
        self.back
            .iter()
            .rev()
            .find(|r| r.in_sidebar())
            .cloned()
            .unwrap_or(match self.route {
                Route::Playlist(_) => Route::Playlists,
                Route::Collection(_) => Route::Collections,
                _ => Route::Podcasts,
            })
    }

    pub fn sign_out(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(ShellEvent::SignedOut {
            switch_server: false,
        });
    }

    /// Signs out to sign in somewhere else.
    pub fn switch_server(&mut self, cx: &mut Context<Self>) {
        cx.emit(ShellEvent::SignedOut {
            switch_server: true,
        });
    }

    /// Collapsed by the setting, or by a narrow window unless opened by hand.
    fn collapsed(&self, window: &Window, cx: &App) -> bool {
        let narrow = window.viewport_size().width < NARROW_WINDOW;
        if narrow {
            !self.open_when_narrow
        } else {
            cx.global::<Settings>().sidebar_collapsed
        }
    }

    fn sidebar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.nav();
        let hidden = cx.global::<Settings>().hidden_pages.clone();
        let inbox = self.inbox;
        let entry = |route: Route, icon: Ph, label: &'static str| Entry {
            count: if matches!(route, Route::Inbox) {
                inbox
            } else {
                0
            },
            route,
            icon,
            label,
        };
        let library = NAV
            .iter()
            .map(|(route, icon, key)| entry(route(), *icon, key))
            // The page you're on stays, so hiding it doesn't strand you.
            .filter(|e| {
                e.route == current
                    || !e
                        .route
                        .name()
                        .is_some_and(|name| hidden.iter().any(|h| h == name))
            })
            .collect();
        let app = vec![
            entry(Route::Stats, Ph::ChartBar, "nav.stats"),
            entry(Route::Settings, Ph::Gear, "nav.settings"),
        ];
        let shell = cx.entity().downgrade();
        Sidebar::new(
            vec![("nav.library", library), ("nav.app", app)],
            current,
            self.collapsed(window, cx),
            cx.global::<crate::session::Session>().display_name(),
            move |route, window, cx| {
                shell
                    .update(cx, |shell, cx| shell.navigate(route, window, cx))
                    .ok();
            },
        )
    }

    /// Counts what's waiting in the inbox, for the sidebar.
    pub fn count_inbox(&mut self, cx: &mut Context<Self>) {
        if crate::offline::is_offline(cx) {
            return;
        }
        let http = crate::ui::request::http(cx);
        self._inbox = crate::ui::request::load(
            cx,
            async move { http.inbox_count().await },
            |shell: &mut Self, count, _| shell.inbox = count.unwrap_or(0),
        );
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let collapsed = self.collapsed(window, cx);
        let room = window.viewport_size().width - crate::ui::sidebar::width(collapsed);
        crate::ui::grid::set_page_width(room, cx);
        let narrow = window.viewport_size().width < NARROW_WINDOW;
        let can_go_back = !self.back.is_empty();
        let full = self.overlay != Overlay::Hidden && self.now_playing.read(cx).is_full();
        let content = v_flex()
            .size_full()
            .track_focus(&self.focus)
            .key_context("Shell")
            .on_action(cx.listener(Self::go_back))
            .on_action(cx.listener(Self::toggle_now_playing))
            .on_action(cx.listener(Self::close_now_playing))
            .on_action(|_: &TogglePlay, _, cx| actions::toggle_play(cx))
            .on_action(|_: &SkipForward, _, cx| actions::skip_forward(cx))
            .on_action(|_: &SkipBack, _, cx| actions::skip_back(cx))
            .on_drop(|dropped: &ExternalPaths, window, cx| {
                let opml = dropped.paths().iter().find(|path| {
                    path.extension().is_some_and(|e| {
                        e.eq_ignore_ascii_case("opml") || e.eq_ignore_ascii_case("xml")
                    })
                });
                if let Some(path) = opml {
                    crate::ui::pages::settings::import_opml(path.clone(), window, cx);
                }
            })
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .font_family(crate::theme::FONT_FAMILY);
        if full {
            return content.child(self.now_playing.clone());
        }
        content
            .child(
                TitleBar::new().child(
                    h_flex()
                        .gap_1()
                        .child(SidebarToggleButton::new().collapsed(collapsed).on_click(
                            cx.listener(move |shell, _, _, cx| {
                                // A narrow window's sidebar opens for now; the
                                // setting is for wide windows.
                                if narrow {
                                    shell.open_when_narrow = !shell.open_when_narrow;
                                    cx.notify();
                                } else {
                                    Settings::update(cx, |s| {
                                        s.sidebar_collapsed = !s.sidebar_collapsed
                                    });
                                    cx.refresh_windows();
                                }
                            }),
                        ))
                        .child(
                            Button::new("back")
                                .icon(Ph::ArrowLeft)
                                .ghost()
                                .small()
                                .disabled(!can_go_back)
                                .labelled(t(cx, "common.back"))
                                .on_click(cx.listener(|shell, _, window, cx| {
                                    shell.go_back(&GoBack, window, cx)
                                })),
                        )
                        .children(crate::ui::activity::button(cx)),
                ),
            )
            .child(
                h_flex()
                    .relative()
                    .items_stretch()
                    .flex_1()
                    .min_h_0()
                    .child(self.sidebar(window, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .relative()
                            .flex()
                            .flex_col()
                            .children(crate::offline::banner(cx))
                            .children(crate::platform::updates::banner(cx))
                            .child(div().flex_1().min_h_0().child(self.page.clone()))
                            .with_animation(
                                ("page", self.shown),
                                Animation::new(Duration::from_millis(220))
                                    .with_easing(ease_out_quint()),
                                |page, delta| {
                                    page.top(px(10. * (1. - delta))).opacity(0.4 + 0.6 * delta)
                                },
                            ),
                    )
                    .children(self.overlay()),
            )
            .child(self.player_bar.clone())
    }
}

/// ⌘ on macOS, Ctrl elsewhere. (`KeyBinding::new` doesn't resolve `secondary-`.)
#[cfg(target_os = "macos")]
macro_rules! secondary {
    ($keys:literal) => {
        concat!("cmd-", $keys)
    };
}
#[cfg(not(target_os = "macos"))]
macro_rules! secondary {
    ($keys:literal) => {
        concat!("ctrl-", $keys)
    };
}

/// A menu item shows its action's first binding, so the ones with a modifier come
/// first: a bare key in a menu would be taken from text fields.
pub fn bind_keys(cx: &mut App) {
    use crate::platform::*;
    actions::bind_focus_keys(cx);
    crate::ui::rewind::bind_keys(cx);
    cx.bind_keys([
        KeyBinding::new(secondary!("p"), TogglePlay, None),
        KeyBinding::new(secondary!("right"), SkipForward, None),
        KeyBinding::new(secondary!("left"), SkipBack, None),
        KeyBinding::new(secondary!("shift-."), SpeedUp, None),
        KeyBinding::new(secondary!("shift-,"), SpeedDown, None),
        KeyBinding::new(secondary!("up"), actions::VolumeUp, None),
        KeyBinding::new(secondary!("down"), actions::VolumeDown, None),
        KeyBinding::new("space", TogglePlay, Some("Shell && !Input")),
        KeyBinding::new("right", SkipForward, Some("Shell && !Input")),
        KeyBinding::new("left", SkipBack, Some("Shell && !Input")),
        KeyBinding::new(secondary!("["), GoBack, Some("Shell")),
        KeyBinding::new("alt-left", GoBack, Some("Shell")),
        KeyBinding::new("escape", CloseNowPlaying, Some("Shell && !Input")),
        KeyBinding::new(secondary!("shift-p"), ToggleNowPlaying, None),
        KeyBinding::new(secondary!("alt-s"), ToggleSidebar, None),
        KeyBinding::new(secondary!("f"), actions::FocusSearch, None),
        KeyBinding::new(secondary!(","), OpenSettings, None),
        KeyBinding::new(secondary!("w"), CloseWindow, None),
        KeyBinding::new(secondary!("q"), actions::Quit, None),
    ]);
    const PAGES: [&str; 9] = [
        secondary!("1"),
        secondary!("2"),
        secondary!("3"),
        secondary!("4"),
        secondary!("5"),
        secondary!("6"),
        secondary!("7"),
        secondary!("8"),
        secondary!("9"),
    ];
    cx.bind_keys(
        PAGES
            .iter()
            .enumerate()
            .map(|(i, keys)| KeyBinding::new(keys, GoToPage(i), None)),
    );
    if cfg!(target_os = "macos") {
        cx.bind_keys([
            KeyBinding::new("cmd-h", HideApp, None),
            KeyBinding::new("cmd-alt-h", HideOthers, None),
            KeyBinding::new("cmd-m", Minimize, None),
        ]);
    }
}
