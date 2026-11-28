//! Home, after the web app's: a greeting, the episode in progress as a hero, the
//! week's listening with shortcuts, then shelves of episodes, podcasts and playlists.

use std::time::Duration;

use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::{Episode, HomeOverview, Playlist, Podcast};

use crate::i18n::{t, tf};
use crate::icons::Ph;
use crate::runtime;
use crate::session::Session;
use crate::ui::cover::Cover;
use crate::ui::motion::{self, PlayIcon};
use crate::ui::player::Player;
use crate::ui::shell::{self, Route, Shell};
use crate::ui::{Loadable, actions, cover, empty, failed};

/// Episode and podcast tiles on the shelves.
const TILE: Pixels = px(168.);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shelf {
    Continue,
    Recent,
    Podcasts,
    Playlists,
}

impl Shelf {
    const ALL: [Shelf; 4] = [
        Shelf::Continue,
        Shelf::Recent,
        Shelf::Podcasts,
        Shelf::Playlists,
    ];

    fn id(self) -> &'static str {
        match self {
            Shelf::Continue => "shelf-continue",
            Shelf::Recent => "shelf-recent",
            Shelf::Podcasts => "shelf-podcasts",
            Shelf::Playlists => "shelf-playlists",
        }
    }
}

pub struct HomePage {
    overview: Loadable<HomeOverview>,
    playlists: Vec<Playlist>,
    player: Entity<Player>,
    shell: WeakEntity<Shell>,
    shelves: [ScrollHandle; 4],
    /// When the overview arrived, so the sections settle in once.
    arrived: Option<std::time::Instant>,
    /// Frames drawn since then: the shelves' widths are known only after one.
    measured: u8,
    _tasks: Vec<Task<()>>,
    _observe: Subscription,
}

impl HomePage {
    pub fn new(shell: WeakEntity<Shell>, player: Entity<Player>, cx: &mut Context<Self>) -> Self {
        let _observe = cx.observe(&player, |_, _, cx| cx.notify());
        let mut page = Self {
            overview: Loadable::Loading,
            playlists: Vec::new(),
            player,
            shell,
            shelves: Default::default(),
            arrived: None,
            measured: 0,
            _tasks: Vec::new(),
            _observe,
        };
        page.load(cx);
        page
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let api = cx.global::<Session>().api();
        let request = {
            let api = api.clone();
            runtime::spawn(async move { api.get_home_overview().await })
        };
        let overview = cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |page, cx| {
                page.overview = match result {
                    Ok(Ok(overview)) => Loadable::Ready(overview),
                    Ok(Err(e)) => Loadable::Failed(e.to_string().into()),
                    Err(e) => Loadable::Failed(e.to_string().into()),
                };
                page.arrived = Some(std::time::Instant::now());
                page.measured = 0;
                cx.notify();
            })
            .ok();
        });
        let request = runtime::spawn(async move { api.get_playlists().await });
        let playlists = cx.spawn(async move |this, cx| {
            if let Ok(Ok(mut playlists)) = request.await {
                playlists.retain(|p| p.episode_count > 0);
                playlists.sort_by_key(|p| (p.is_system_playlist, p.name.to_lowercase()));
                this.update(cx, |page, cx| {
                    page.playlists = playlists;
                    cx.notify();
                })
                .ok();
            }
        });
        self._tasks = vec![overview, playlists];
    }

    fn greeting(cx: &App) -> SharedString {
        use chrono::Timelike as _;
        let name = cx.global::<Session>().display_name();
        let key = match chrono::Local::now().hour() {
            5..=11 => "home.good_morning",
            12..=17 => "home.good_afternoon",
            _ => "home.good_evening",
        };
        tf(cx, key, &[("name", &name)])
    }

    fn handle(&self, shelf: Shelf) -> &ScrollHandle {
        &self.shelves[Shelf::ALL.iter().position(|s| *s == shelf).unwrap_or(0)]
    }

    /// Scrolls a shelf most of its width left (`-1.`) or right (`1.`), easing there.
    fn scroll_shelf(&mut self, shelf: Shelf, direction: f32, cx: &mut Context<Self>) {
        let handle = self.handle(shelf).clone();
        let from = handle.offset();
        let max = handle.max_offset();
        let step = handle.bounds().size.width * 0.8;
        let target = (from.x - step * direction).clamp(-max.x, px(0.));
        if cx.reduce_motion() {
            handle.set_offset(point(target, from.y));
            cx.notify();
            return;
        }
        const FRAMES: u32 = 20;
        cx.spawn(async move |this, cx| {
            for frame in 1..=FRAMES {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let t = frame as f32 / FRAMES as f32;
                let eased = 1. - (1. - t).powi(3);
                handle.set_offset(point(from.x + (target - from.x) * eased, from.y));
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// A titled, sideways-scrolling row, with arrows and faded edges when there's
    /// more to either side.
    fn shelf(
        &self,
        shelf: Shelf,
        title: SharedString,
        see_all: Option<Route>,
        items: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let handle = self.handle(shelf).clone();
        let (offset, max) = (handle.offset().x, handle.max_offset().x);
        let can_left = offset < px(-1.);
        let can_right = max > px(1.) && -offset < max - px(1.);
        let arrow = |left: bool, cx: &mut Context<Self>| {
            div()
                .id(if left { "left" } else { "right" })
                .absolute()
                .top(TILE / 2. - px(18.))
                .when(left, |d| d.left_1())
                .when(!left, |d| d.right_1())
                .size(px(36.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(cx.theme().popover)
                .border_1()
                .border_color(cx.theme().border)
                .shadow_md()
                .cursor_pointer()
                .hover(|d| d.bg(cx.theme().secondary_hover))
                .child(Icon::new(if left { Ph::CaretLeft } else { Ph::CaretRight }))
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.scroll_shelf(shelf, if left { -1. } else { 1. }, cx)
                }))
        };
        let left_arrow = can_left.then(|| arrow(true, cx));
        let right_arrow = can_right.then(|| arrow(false, cx));
        let theme = cx.theme();
        let fade = |left: bool| {
            let (from, to) = (theme.background, theme.background.opacity(0.));
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .w(px(64.))
                .when(left, |d| d.left_0())
                .when(!left, |d| d.right_0())
                .bg(linear_gradient(
                    if left { 90. } else { 270. },
                    linear_color_stop(from, 0.),
                    linear_color_stop(to, 1.),
                ))
        };
        let muted = theme.muted_foreground;
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .items_end()
                    .justify_between()
                    .child(section_title(title, cx))
                    .when_some(see_all, |row, route| {
                        row.child(
                            h_flex()
                                .id(SharedString::from(format!("see-all-{}", shelf.id())))
                                .gap_0p5()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(muted)
                                .cursor_pointer()
                                .hover(|d| d.text_color(crate::theme::accent(cx)))
                                .on_click(move |_, window, cx| shell::go(route.clone(), window, cx))
                                .child(t(cx, "home.see_all"))
                                .child(Icon::new(Ph::CaretRight).size(px(14.))),
                        )
                    }),
            )
            .child(
                div()
                    .id((shelf.id(), 1usize))
                    .relative()
                    .child(
                        h_flex()
                            .id(shelf.id())
                            .items_start()
                            .gap_3()
                            .pb_2()
                            .overflow_x_scroll()
                            .track_scroll(&handle)
                            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                            .children(items),
                    )
                    .when(can_left, |d| d.child(fade(true)))
                    .when(can_right, |d| d.child(fade(false)))
                    .children(left_arrow)
                    .children(right_arrow),
            )
            .into_any_element()
    }

    /// The episode in progress, big, tinted with its cover.
    fn hero(&self, episode: &Episode, cx: &mut Context<Self>) -> AnyElement {
        let player = self.player.read(cx);
        let current = player.current_id() == Some(episode.episode_id);
        let playing = current && player.is_playing();
        let art = episode.episode_artwork.clone();
        let wash = crate::art_colors::wash(&art, cx);
        let accent =
            crate::art_colors::accent(&art, cx).unwrap_or_else(|| crate::theme::accent(cx));
        let on_accent = crate::art_colors::text_on(accent);
        let theme = cx.theme().clone();
        let fraction = progress(episode).unwrap_or(0.0);
        let left = (episode.episode_duration - episode.listen_duration.unwrap_or(0)).max(0);
        let (open, play) = (episode.clone(), episode.clone());
        let podcast_id = episode.podcast_id;
        let id = episode.episode_id as u64;

        let resume = h_flex()
            .id("hero-resume")
            .gap_2()
            .px_5()
            .py_2()
            .rounded_full()
            .bg(accent)
            .text_color(on_accent)
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .hover(|b| b.opacity(0.9))
            .on_click(move |_, _, cx| {
                if current {
                    actions::toggle_play(cx);
                } else {
                    actions::play(play.clone(), cx);
                }
            })
            .child(PlayIcon::new("hero-play-icon", playing, px(16.), on_accent))
            .child(t(
                cx,
                if playing {
                    "player.pause"
                } else {
                    "episode.resume"
                },
            ));

        crate::ui::hero_backdrop(wash, &theme)
            .child(
                h_flex()
                    .gap_6()
                    .child(div().rounded(px(12.)).shadow_lg().child(cover(
                        ("hero-art", id),
                        &art,
                        px(148.),
                        cx,
                    )))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(accent)
                                    .child(t(cx, "home.continue_listening").to_uppercase()),
                            )
                            .child(
                                div()
                                    .id("hero-title")
                                    .text_2xl()
                                    .font_weight(FontWeight::BOLD)
                                    .line_clamp(2)
                                    .cursor_pointer()
                                    .hover(|d| d.underline())
                                    .on_click(move |_, window, cx| {
                                        shell::go(
                                            Route::Episode(Box::new(open.clone())),
                                            window,
                                            cx,
                                        )
                                    })
                                    .child(episode.episode_title.clone()),
                            )
                            .when_some(episode.podcast_name.clone(), |col, name| {
                                col.child(
                                    div()
                                        .id("hero-podcast")
                                        .text_sm()
                                        .text_color(theme.muted_foreground)
                                        .truncate()
                                        .when_some(podcast_id, |d, id| {
                                            d.cursor_pointer()
                                                .hover(|d| d.text_color(accent))
                                                .on_click(move |_, window, cx| {
                                                    shell::go_to_podcast(id, window, cx)
                                                })
                                        })
                                        .child(name),
                                )
                            })
                            .child(
                                div()
                                    .mt_2()
                                    .h(px(4.))
                                    .w_full()
                                    .max_w(px(420.))
                                    .rounded_full()
                                    .bg(theme.foreground.opacity(0.15))
                                    .child(
                                        div()
                                            .h_full()
                                            .rounded_full()
                                            .bg(accent)
                                            .w(relative(fraction)),
                                    ),
                            )
                            .child(h_flex().pt_2().gap_4().child(resume).when_some(
                                crate::ui::length(left, cx),
                                |row, left| {
                                    row.child(
                                        div()
                                            .text_sm()
                                            .text_color(theme.muted_foreground)
                                            .child(tf(cx, "home.time_left", &[("time", &left)])),
                                    )
                                },
                            )),
                    ),
            )
            .into_any_element()
    }

    /// This week's listening, then shortcuts to the lists.
    fn strip(&self, overview: &HomeOverview, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let accent = crate::theme::accent(cx);
        let week = &overview.weekly_stats;
        let listened = crate::ui::length(week.seconds_listened, cx)
            .unwrap_or_else(|| tf(cx, "time.minutes", &[("minutes", &0)]));
        let stat = |icon: Ph, value: SharedString, label: SharedString| {
            h_flex()
                .gap_1p5()
                .child(Icon::new(icon).size(px(17.)).text_color(accent))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(value))
                .child(div().text_color(theme.muted_foreground).child(label))
        };
        let chips = [
            (Ph::Rss, "nav.feed", None, Route::Feed),
            (
                Ph::Queue,
                "nav.queue",
                Some(overview.queue_count),
                Route::Queue,
            ),
            (
                Ph::BookmarkSimple,
                "nav.saved",
                Some(overview.saved_count),
                Route::Saved,
            ),
            (
                Ph::DownloadSimple,
                "nav.downloads",
                Some(overview.downloaded_count),
                Route::Downloads,
            ),
            (
                Ph::ClockCounterClockwise,
                "nav.history",
                None,
                Route::History,
            ),
        ];
        let on_accent = crate::art_colors::text_on(accent);
        h_flex()
            .w_full()
            .flex_wrap()
            .justify_between()
            .gap_3()
            .child(
                h_flex()
                    .id("week")
                    .gap_4()
                    .text_sm()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t(cx, "home.this_week")),
                    )
                    .child(stat(Ph::Clock, listened, t(cx, "home.listened")))
                    .child(stat(
                        Ph::CheckCircle,
                        week.episodes_completed.to_string().into(),
                        t(cx, "home.completed"),
                    )),
            )
            .child(h_flex().flex_wrap().gap_2().children(chips.into_iter().map(
                |(icon, key, count, route)| {
                    h_flex()
                        .id(key)
                        .gap_1p5()
                        .px_3()
                        .py_1p5()
                        .rounded_full()
                        .text_sm()
                        .bg(theme.muted)
                        .border_1()
                        .border_color(theme.border.opacity(0.6))
                        .cursor_pointer()
                        .hover(|d| d.bg(theme.secondary_hover))
                        .on_click(move |_, window, cx| shell::go(route.clone(), window, cx))
                        .child(Icon::new(icon).size(px(16.)))
                        .child(t(cx, key))
                        .when_some(count.filter(|c| *c > 0), |chip, count| {
                            chip.child(
                                div()
                                    .min_w(px(18.))
                                    .px_1()
                                    .rounded_full()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_center()
                                    .bg(accent)
                                    .text_color(on_accent)
                                    .child(count.to_string()),
                            )
                        })
                },
            )))
            .into_any_element()
    }
}

fn section_title(title: SharedString, cx: &App) -> Div {
    div()
        .text_xl()
        .font_weight(FontWeight::BOLD)
        .text_color(cx.theme().foreground)
        .child(title)
}

/// How far into the episode, 0–1, if started and not finished.
fn progress(episode: &Episode) -> Option<f32> {
    let listened = episode.listen_duration? as f32;
    let total = episode.episode_duration as f32;
    (!episode.completed && listened > 0.0 && total > 0.0)
        .then(|| (listened / total).clamp(0.0, 1.0))
}

/// An episode on a shelf: cover with its progress and a play button, title, podcast.
fn episode_tile(
    episode: &Episode,
    current: bool,
    playing: bool,
    accent: Option<Hsla>,
    cx: &App,
) -> AnyElement {
    let id = episode.episode_id as u64;
    let theme = cx.theme();
    let accent = accent.unwrap_or_else(|| crate::theme::accent(cx));
    let on_accent = crate::art_colors::text_on(accent);
    let group: SharedString = format!("tile-{id}").into();
    let (play, open) = (episode.clone(), episode.clone());
    let podcast_id = episode.podcast_id;
    let detail = match progress(episode) {
        Some(_) => crate::ui::length(
            (episode.episode_duration - episode.listen_duration.unwrap_or(0)).max(0),
            cx,
        )
        .map(|left| tf(cx, "home.time_left", &[("time", &left)])),
        None if episode.completed => Some(t(cx, "episode.played")),
        None => crate::ui::length(episode.episode_duration, cx),
    };
    let art = div()
        .relative()
        .size(TILE)
        .rounded(px(10.))
        .overflow_hidden()
        .when(episode.completed, |d| d.opacity(0.6))
        .child(Cover::new(
            ("tile-art", id),
            &episode.episode_artwork,
            None,
            px(10.),
        ))
        .when_some(progress(episode), |art, fraction| {
            art.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(4.))
                    .bg(black().opacity(0.45))
                    .child(div().h_full().bg(accent).w(relative(fraction))),
            )
        })
        .child(
            div()
                .id(("tile-play", id))
                .absolute()
                .right_2()
                .bottom(px(10.))
                .size(px(40.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(accent)
                .shadow_lg()
                .cursor_pointer()
                .when(!current, |b| {
                    b.opacity(0.).group_hover(group.clone(), |b| b.opacity(1.))
                })
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    if current {
                        actions::toggle_play(cx);
                    } else {
                        actions::play(play.clone(), cx);
                    }
                })
                .child(PlayIcon::new(
                    ("tile-play-icon", id),
                    current && playing,
                    px(18.),
                    on_accent,
                )),
        );
    let tile = v_flex()
        .id(("tile", id))
        .group(group.clone())
        .w(TILE)
        .flex_shrink_0()
        .gap_1()
        .cursor_pointer()
        .on_click(move |_, window, cx| {
            shell::go(Route::Episode(Box::new(open.clone())), window, cx)
        })
        .child(art)
        .child(
            div()
                .pt_1()
                .h(px(46.))
                .text_sm()
                .line_height(px(20.))
                .font_weight(FontWeight::SEMIBOLD)
                .line_clamp(2)
                .child(episode.episode_title.clone()),
        )
        .when_some(episode.podcast_name.clone(), |tile, name| {
            tile.child(
                div()
                    .id(("tile-podcast", id))
                    .text_xs()
                    .text_color(accent)
                    .truncate()
                    .when_some(podcast_id, |d, podcast| {
                        d.hover(|d| d.underline()).on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            shell::go_to_podcast(podcast, window, cx)
                        })
                    })
                    .child(name),
            )
        })
        .when_some(detail, |tile, detail| {
            tile.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(detail),
            )
        });
    motion::lift(("tile-lift", id), px(10.), tile).into_any_element()
}

pub fn podcast_card(podcast: &Podcast, shell: WeakEntity<Shell>, cx: &App) -> AnyElement {
    let id = podcast.podcastid as u64;
    let theme = cx.theme();
    let target = podcast.clone();
    let card = v_flex()
        .id(("podcast-card", id))
        .w(px(168.))
        .flex_shrink_0()
        .gap_2()
        .p_2()
        .rounded(theme.radius_lg)
        .cursor_pointer()
        .hover(|card| card.bg(theme.list_hover))
        .on_click(move |_, window, cx| {
            let route = Route::Podcast(Box::new(target.clone()));
            shell
                .update(cx, |shell, cx| shell.navigate(route, window, cx))
                .ok();
        })
        .child(cover(
            ("podcast-card-art", id),
            &podcast.artworkurl,
            px(152.),
            cx,
        ))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .line_clamp(2)
                .child(podcast.podcastname.clone()),
        )
        .when(!podcast.author.is_empty(), |card| {
            card.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .truncate()
                    .child(podcast.author.clone()),
            )
        });
    motion::lift(("podcast-lift", id), theme.radius_lg, card).into_any_element()
}

impl Render for HomePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let overview = match &self.overview {
            Loadable::Loading => return crate::ui::skeleton::home(cx),
            Loadable::Failed(message) => return failed(message, cx),
            Loadable::Ready(overview) => overview.clone(),
        };
        // The shelves learn their widths from the first frame; draw once more so the
        // scroll arrows show up.
        if self.measured < 2 {
            self.measured += 1;
            window.request_animation_frame();
        }
        let player = self.player.read(cx);
        let (current, playing) = (player.current_id(), player.is_playing());

        let nothing = overview.in_progress_episodes.is_empty()
            && overview.recent_episodes.is_empty()
            && overview.top_podcasts.is_empty();
        let fresh = self
            .arrived
            .is_some_and(|t| t.elapsed() < motion::STAGGER_WINDOW);

        let mut sections: Vec<AnyElement> = Vec::new();
        let (hero, rest) = match overview.in_progress_episodes.split_first() {
            Some((first, rest)) => (Some(first), rest),
            None => (None, &[][..]),
        };
        if let Some(hero) = hero {
            sections.push(self.hero(hero, cx));
        }
        sections.push(self.strip(&overview, cx));
        let tiles = |episodes: &[Episode], cx: &mut Context<Self>| -> Vec<AnyElement> {
            episodes
                .iter()
                .map(|e| {
                    let accent = crate::art_colors::accent(&e.episode_artwork, cx);
                    episode_tile(e, current == Some(e.episode_id), playing, accent, cx)
                })
                .collect()
        };
        if !rest.is_empty() {
            let items = tiles(rest, cx);
            sections.push(self.shelf(
                Shelf::Continue,
                t(cx, "home.continue_listening"),
                None,
                items,
                cx,
            ));
        }
        if !overview.recent_episodes.is_empty() {
            let items = tiles(&overview.recent_episodes, cx);
            sections.push(self.shelf(
                Shelf::Recent,
                t(cx, "home.recent_episodes"),
                Some(Route::Feed),
                items,
                cx,
            ));
        }
        if !overview.top_podcasts.is_empty() {
            let items = overview
                .top_podcasts
                .iter()
                .map(|p| podcast_card(p, self.shell.clone(), cx))
                .collect();
            sections.push(self.shelf(
                Shelf::Podcasts,
                t(cx, "home.top_podcasts"),
                Some(Route::Podcasts),
                items,
                cx,
            ));
        }
        if !self.playlists.is_empty() {
            let items = self
                .playlists
                .iter()
                .map(|p| super::playlists::card(p, cx))
                .collect();
            sections.push(self.shelf(
                Shelf::Playlists,
                t(cx, "home.playlists"),
                Some(Route::Playlists),
                items,
                cx,
            ));
        }

        div()
            .id("home")
            .size_full()
            .overflow_y_scroll()
            .px_8()
            .pt_6()
            .pb_10()
            .child(
                v_flex()
                    .gap_8()
                    .child(
                        div()
                            .text_3xl()
                            .font_weight(FontWeight::BOLD)
                            .child(Self::greeting(cx)),
                    )
                    .when(nothing, |col| {
                        col.child(div().h(px(360.)).child(empty(
                            Ph::Compass,
                            t(cx, "home.welcome_title"),
                            t(cx, "home.welcome_body"),
                            cx,
                        )))
                    })
                    .children(sections.into_iter().enumerate().map(|(i, section)| {
                        if fresh {
                            motion::stagger(("home-in", i), i * 2, section)
                        } else {
                            section
                        }
                    })),
            )
            .into_any_element()
    }
}
