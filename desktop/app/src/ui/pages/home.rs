//! Home: a welcome, what's in progress, the newest episodes and the most-played
//! podcasts.

use std::rc::Rc;

use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::{Episode, HomeOverview, Podcast};

use crate::i18n::{t, tf};
use crate::icons::{Fill, Ph};
use crate::runtime;
use crate::session::Session;
use crate::ui::episode_row::{self, EpisodeRow};
use crate::ui::player::Player;
use crate::ui::shell::{Route, Shell};
use crate::ui::{Loadable, actions, cover, failed};

pub struct HomePage {
    overview: Loadable<HomeOverview>,
    player: Entity<Player>,
    shell: WeakEntity<Shell>,
    _task: Option<Task<()>>,
    _observe: Subscription,
}

impl HomePage {
    pub fn new(shell: WeakEntity<Shell>, player: Entity<Player>, cx: &mut Context<Self>) -> Self {
        let _observe = cx.observe(&player, |_, _, cx| cx.notify());
        let mut page = Self {
            overview: Loadable::Loading,
            player,
            shell,
            _task: None,
            _observe,
        };
        page.load(cx);
        page
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let api = cx.global::<Session>().api();
        let request = runtime::spawn(async move { api.get_home_overview().await });
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |page, cx| {
                page.overview = match result {
                    Ok(Ok(overview)) => Loadable::Ready(overview),
                    Ok(Err(e)) => Loadable::Failed(e.to_string().into()),
                    Err(e) => Loadable::Failed(e.to_string().into()),
                };
                cx.notify();
            })
            .ok();
        }));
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
}

fn section(title: SharedString, cx: &App) -> Div {
    div()
        .pt_8()
        .pb_3()
        .text_lg()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().foreground)
        .child(title)
}

/// A card for an episode that's in progress: big cover, title, how much is left.
fn continue_card(episode: &Episode, current: bool, playing: bool, cx: &App) -> AnyElement {
    let id = episode.episode_id as u64;
    let listened = episode.listen_duration.unwrap_or(0).max(0);
    let total = episode.episode_duration.max(1);
    let fraction = (listened as f32 / total as f32).clamp(0.0, 1.0);
    let left = (total - listened).max(0);
    let accent = crate::theme::accent(cx);
    let theme = cx.theme();
    let play = episode.clone();
    let card = v_flex()
        .id(("continue", id))
        .w(px(184.))
        .flex_shrink_0()
        .gap_2()
        .p_2()
        .rounded(theme.radius_lg)
        .cursor_pointer()
        .hover(|card| card.bg(theme.list_hover))
        .on_click(move |_, _, cx| {
            if current {
                actions::toggle_play(cx);
            } else {
                actions::play(play.clone(), cx);
            }
        })
        .child(
            div()
                .relative()
                .child(cover(
                    ("continue-art", id),
                    &episode.episode_artwork,
                    px(168.),
                    cx,
                ))
                .child(
                    div()
                        .absolute()
                        .bottom_2()
                        .right_2()
                        .size(px(36.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(theme.primary)
                        .shadow_md()
                        .child(
                            Icon::new(if current && playing {
                                Fill(Ph::Pause)
                            } else {
                                Fill(Ph::Play)
                            })
                            .text_color(theme.primary_foreground),
                        ),
                ),
        )
        .child(
            div()
                .h(px(40.))
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .line_clamp(2)
                .child(episode.episode_title.clone()),
        )
        .child(
            div()
                .h(px(3.))
                .w_full()
                .rounded_full()
                .bg(theme.muted)
                .child(
                    div()
                        .h_full()
                        .rounded_full()
                        .bg(accent)
                        .w(relative(fraction)),
                ),
        )
        .when_some(crate::ui::length(left, cx), |card, left| {
            card.child(div().text_xs().text_color(theme.muted_foreground).child(tf(
                cx,
                "home.time_left",
                &[("time", &left)],
            )))
        });
    crate::ui::motion::lift(("continue-lift", id), theme.radius_lg, card).into_any_element()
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
    crate::ui::motion::lift(("podcast-lift", id), theme.radius_lg, card).into_any_element()
}

impl Render for HomePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let overview = match &self.overview {
            Loadable::Loading => return crate::ui::skeleton::home(cx),
            Loadable::Failed(message) => return failed(message, cx),
            Loadable::Ready(overview) => overview,
        };
        let player = self.player.read(cx);
        let (current, playing) = (player.current_id(), player.is_playing());
        let theme = cx.theme();

        let stats = [
            (Ph::Queue, "nav.queue", overview.queue_count, Route::Queue),
            (
                Ph::BookmarkSimple,
                "nav.saved",
                overview.saved_count,
                Route::Saved,
            ),
            (
                Ph::DownloadSimple,
                "nav.downloads",
                overview.downloaded_count,
                Route::Downloads,
            ),
        ];
        let stat_row =
            h_flex()
                .gap_3()
                .pt_6()
                .children(stats.into_iter().map(|(icon, key, count, route)| {
                    let shell = self.shell.clone();
                    h_flex()
                        .id(key)
                        .gap_3()
                        .px_4()
                        .py_3()
                        .min_w(px(180.))
                        .rounded(theme.radius_lg)
                        .bg(theme.muted)
                        .cursor_pointer()
                        .hover(|tile| tile.bg(theme.secondary_hover))
                        .on_click(move |_, window, cx| {
                            let route = route.clone();
                            shell
                                .update(cx, |shell, cx| shell.navigate(route, window, cx))
                                .ok();
                        })
                        .child(
                            Icon::new(icon)
                                .size(px(22.))
                                .text_color(crate::theme::accent(cx)),
                        )
                        .child(
                            v_flex()
                                .child(
                                    div()
                                        .text_xl()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(count.to_string()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(t(cx, key)),
                                ),
                        )
                }));

        let page = cx.entity().downgrade();
        let on_changed: episode_row::OnChanged = Rc::new(move |id, change, _, cx| {
            page.update(cx, |page, cx| {
                if let Loadable::Ready(o) = &mut page.overview
                    && let Some(e) = o.recent_episodes.iter_mut().find(|e| e.episode_id == id)
                {
                    episode_row::apply_change(e, change);
                    cx.notify();
                }
            })
            .ok();
        });

        div()
            .id("home")
            .size_full()
            .overflow_y_scroll()
            .px_8()
            .pt_6()
            .pb_8()
            .child(
                div()
                    .text_3xl()
                    .font_weight(FontWeight::BOLD)
                    .child(Self::greeting(cx)),
            )
            .child(stat_row)
            .when(!overview.in_progress_episodes.is_empty(), |page| {
                page.child(section(t(cx, "home.continue_listening"), cx))
                    .child(
                        h_flex()
                            .id("continue-row")
                            .items_start()
                            .gap_2()
                            .overflow_x_scroll()
                            .children(overview.in_progress_episodes.iter().map(|e| {
                                continue_card(e, current == Some(e.episode_id), playing, cx)
                            })),
                    )
            })
            .when(!overview.top_podcasts.is_empty(), |page| {
                page.child(section(t(cx, "home.top_podcasts"), cx)).child(
                    h_flex()
                        .id("top-podcasts")
                        .items_start()
                        .gap_2()
                        .overflow_x_scroll()
                        .children(
                            overview
                                .top_podcasts
                                .iter()
                                .map(|p| podcast_card(p, self.shell.clone(), cx)),
                        ),
                )
            })
            .when(!overview.recent_episodes.is_empty(), |page| {
                page.child(section(t(cx, "home.recent_episodes"), cx))
                    .child(
                        v_flex()
                            .gap_1()
                            .children(overview.recent_episodes.iter().take(12).map(|e| {
                                EpisodeRow::new(e.clone())
                                    .current(current == Some(e.episode_id), playing)
                                    .on_changed(on_changed.clone())
                            })),
                    )
            })
            .into_any_element()
    }
}
