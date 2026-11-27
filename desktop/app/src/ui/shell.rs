//! The signed-in window: title bar, sidebar, the current page and the player bar.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::sidebar::{
    Sidebar, SidebarCollapsible, SidebarFooter, SidebarGroup, SidebarHeader, SidebarMenu,
    SidebarMenuItem, SidebarToggleButton,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, TitleBar, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::Podcast;

use crate::i18n::t;
use crate::icons::{Fill, Ph};
use crate::settings::Settings;
use crate::ui::actions::{self, GoBack, SkipBack, SkipForward, TogglePlay};
use crate::ui::pages::{EpisodesPage, HomePage, PodcastsPage, SettingsPage, Source};
use crate::ui::player::Player;
use crate::ui::player_bar::PlayerBar;

#[derive(Debug, Clone)]
pub enum Route {
    Home,
    Feed,
    Podcasts,
    Podcast(Box<Podcast>),
    Queue,
    Saved,
    History,
    Downloads,
    Settings,
}

impl PartialEq for Route {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Route::Podcast(a), Route::Podcast(b)) => a.podcastid == b.podcastid,
            (a, b) => std::mem::discriminant(a) == std::mem::discriminant(b),
        }
    }
}

impl Route {
    /// Where the route sits in the sidebar.
    fn nav(&self) -> Route {
        match self {
            Route::Podcast(_) => Route::Podcasts,
            other => other.clone(),
        }
    }
}

/// A sidebar entry: route, icon, label key.
type NavEntry = (fn() -> Route, Ph, &'static str);

const NAV: &[NavEntry] = &[
    (|| Route::Home, Ph::House, "nav.home"),
    (|| Route::Feed, Ph::Rss, "nav.feed"),
    (|| Route::Podcasts, Ph::MicrophoneStage, "nav.podcasts"),
    (|| Route::Queue, Ph::Queue, "nav.queue"),
    (|| Route::Saved, Ph::BookmarkSimple, "nav.saved"),
    (|| Route::History, Ph::ClockCounterClockwise, "nav.history"),
    (|| Route::Downloads, Ph::DownloadSimple, "nav.downloads"),
];

pub enum ShellEvent {
    SignedOut,
}

impl EventEmitter<ShellEvent> for Shell {}

pub struct Shell {
    route: Route,
    back: Vec<Route>,
    page: AnyView,
    player: Entity<Player>,
    player_bar: Entity<PlayerBar>,
    focus: FocusHandle,
}

impl Shell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let player = cx.new(Player::new);
        let player_bar = cx.new(|cx| PlayerBar::new(player.clone(), window, cx));
        let page = Self::build(
            &Route::Home,
            cx.entity().downgrade(),
            player.clone(),
            window,
            cx,
        );
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            route: Route::Home,
            back: Vec::new(),
            page,
            player,
            player_bar,
            focus,
        }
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
            Route::Settings => cx.new(|cx| SettingsPage::new(shell, cx)).into(),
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
            Route::Downloads => cx
                .new(|cx| EpisodesPage::new(Source::Downloads, player, cx))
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

    fn go_back(&mut self, _: &GoBack, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(route) = self.back.pop() {
            self.route = route;
            self.show(window, cx);
        }
    }

    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.page = Self::build(
            &self.route,
            cx.entity().downgrade(),
            self.player.clone(),
            window,
            cx,
        );
        cx.notify();
    }

    pub fn sign_out(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(ShellEvent::SignedOut);
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let collapsed = cx.global::<Settings>().sidebar_collapsed;
        let current = self.route.nav();
        let shell = cx.entity().downgrade();
        let item = |route: Route, icon: Ph, key: &str, cx: &App| {
            let active = current == route;
            let shell = shell.clone();
            let icon: Icon = if active {
                Fill(icon).into()
            } else {
                icon.into()
            };
            SidebarMenuItem::new(t(cx, key))
                .icon(icon)
                .active(active)
                .on_click(move |_, window, cx| {
                    let route = route.clone();
                    shell
                        .update(cx, |shell, cx| shell.navigate(route, window, cx))
                        .ok();
                })
        };
        let menu = SidebarMenu::new().children(
            NAV.iter()
                .map(|(route, icon, key)| item(route(), *icon, key, cx)),
        );
        let session = cx.global::<crate::session::Session>();
        let name = session.display_name();
        Sidebar::new("sidebar")
            .collapsible(SidebarCollapsible::Icon)
            .collapsed(collapsed)
            .w(px(232.))
            .header(
                SidebarHeader::new().child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .child(img("images/logo.png").size(px(28.)).rounded(px(6.)).flex_shrink_0())
                        .when(!collapsed, |h| {
                            h.child(div().text_lg().font_weight(FontWeight::BOLD).child("PinePods"))
                        }),
                ),
            )
            .child(SidebarGroup::new(t(cx, "nav.library")).child(menu))
            .child(
                SidebarGroup::new(t(cx, "nav.app")).child(SidebarMenu::new().child(item(
                    Route::Settings,
                    Ph::Gear,
                    "nav.settings",
                    cx,
                ))),
            )
            .footer(
                SidebarFooter::new().child(
                    h_flex()
                        .gap_2()
                        .min_w_0()
                        .child(Icon::new(Ph::UserCircle).text_color(cx.theme().muted_foreground))
                        .when(!collapsed, |row| {
                            row.child(div().text_sm().truncate().child(name))
                        }),
                ),
            )
    }
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let collapsed = cx.global::<Settings>().sidebar_collapsed;
        let can_go_back = !self.back.is_empty();
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .key_context("Shell")
            .on_action(cx.listener(Self::go_back))
            .on_action(|_: &TogglePlay, _, cx| actions::toggle_play(cx))
            .on_action(|_: &SkipForward, _, cx| actions::skip_forward(cx))
            .on_action(|_: &SkipBack, _, cx| actions::skip_back(cx))
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .font_family(crate::theme::FONT_FAMILY)
            .child(
                TitleBar::new().child(
                    h_flex()
                        .gap_1()
                        .child(SidebarToggleButton::new().collapsed(collapsed).on_click(
                            |_, _, cx| {
                                Settings::update(cx, |s| {
                                    s.sidebar_collapsed = !s.sidebar_collapsed
                                });
                                cx.refresh_windows();
                            },
                        ))
                        .child(
                            Button::new("back")
                                .icon(Ph::ArrowLeft)
                                .ghost()
                                .small()
                                .disabled(!can_go_back)
                                .tooltip(t(cx, "common.back"))
                                .on_click(cx.listener(|shell, _, window, cx| {
                                    shell.go_back(&GoBack, window, cx)
                                })),
                        ),
                ),
            )
            .child(
                h_flex()
                    .items_stretch()
                    .flex_1()
                    .min_h_0()
                    .child(self.sidebar(cx))
                    .child(div().flex_1().min_w_0().h_full().child(self.page.clone())),
            )
            .child(self.player_bar.clone())
    }
}

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("space", TogglePlay, Some("Shell && !Input")),
        KeyBinding::new("right", SkipForward, Some("Shell && !Input")),
        KeyBinding::new("left", SkipBack, Some("Shell && !Input")),
        KeyBinding::new("cmd-[", GoBack, Some("Shell")),
        KeyBinding::new("alt-left", GoBack, Some("Shell")),
        KeyBinding::new("cmd-q", actions::Quit, None),
    ]);
}
