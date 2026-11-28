//! A page that's a list of episodes: the feed, queue, saved, history, downloads, and a
//! podcast's episodes. Long lists are virtualized.

use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::dialog::DialogButtonProps;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::{Episode, Playlist, Podcast};

use crate::i18n::{t, tf, tn};
use crate::icons::Ph;
use crate::runtime;
use crate::session::Session;
use crate::ui::actions::Change;
use crate::ui::episode_row::{self, EpisodeRow};
use crate::ui::player::Player;
use crate::ui::{Loadable, empty, failed, motion, page_header};

#[derive(Debug, Clone)]
pub enum Source {
    Feed,
    Queue,
    Saved,
    History,
    Downloads,
    Podcast(Box<Podcast>),
    Playlist(Box<Playlist>),
}

impl Source {
    fn title_key(&self) -> &'static str {
        match self {
            Source::Feed => "nav.feed",
            Source::Queue => "nav.queue",
            Source::Saved => "nav.saved",
            Source::History => "nav.history",
            Source::Downloads => "nav.downloads",
            Source::Podcast(_) | Source::Playlist(_) => "",
        }
    }

    fn empty(&self) -> (Ph, &'static str, &'static str) {
        match self {
            Source::Feed => (Ph::Rss, "empty.feed_title", "empty.feed_body"),
            Source::Queue => (Ph::Queue, "empty.queue_title", "empty.queue_body"),
            Source::Saved => (Ph::BookmarkSimple, "empty.saved_title", "empty.saved_body"),
            Source::History => (
                Ph::ClockCounterClockwise,
                "empty.history_title",
                "empty.history_body",
            ),
            Source::Downloads => (
                Ph::DownloadSimple,
                "empty.downloads_title",
                "empty.downloads_body",
            ),
            Source::Podcast(_) => (
                Ph::MicrophoneStage,
                "empty.podcast_title",
                "empty.podcast_body",
            ),
            Source::Playlist(_) => (Ph::Playlist, "empty.playlist_title", "empty.playlist_body"),
        }
    }

    /// Whether an episode stops belonging here after `change`.
    fn drops(&self, change: Change) -> bool {
        matches!(
            (self, change),
            (Source::Queue, Change::Unqueue)
                | (Source::Saved, Change::Unsave)
                | (Source::Downloads, Change::DeleteDownload)
        )
    }
}

pub struct EpisodesPage {
    source: Source,
    episodes: Loadable<Vec<Episode>>,
    player: Entity<Player>,
    scroll: UniformListScrollHandle,
    /// Shown inside another page, which draws the title and padding.
    embedded: bool,
    /// When the list arrived, so its first rows settle in once (not on scrolling).
    arrived: Option<std::time::Instant>,
    _task: Option<Task<()>>,
    _observe: Subscription,
}

impl EpisodesPage {
    pub fn new(source: Source, player: Entity<Player>, cx: &mut Context<Self>) -> Self {
        let _observe = cx.observe(&player, |_, _, cx| cx.notify());
        let mut page = Self {
            source,
            episodes: Loadable::Loading,
            player,
            scroll: UniformListScrollHandle::new(),
            embedded: false,
            arrived: None,
            _task: None,
            _observe,
        };
        page.load(cx);
        page
    }

    pub fn hide_header(&mut self) {
        self.embedded = true;
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.load(cx);
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let api = cx.global::<Session>().api();
        let source = self.source.clone();
        let request = runtime::spawn(async move {
            let episodes: Vec<Episode> = match source {
                Source::Feed => api.get_recent_episodes().await?,
                Source::Queue => api
                    .get_queue()
                    .await?
                    .into_iter()
                    .map(|q| q.episode)
                    .collect(),
                Source::Saved => api.get_saved().await?,
                Source::History => api.get_history().await?,
                Source::Downloads => api
                    .get_downloads()
                    .await?
                    .into_iter()
                    .map(|d| {
                        let mut episode = d.episode;
                        if episode.episode_artwork.is_empty() {
                            episode.episode_artwork = d.artwork_url;
                        }
                        episode
                    })
                    .collect(),
                Source::Playlist(playlist) => {
                    api.get_playlist_episodes(playlist.playlist_id).await?
                }
                Source::Podcast(podcast) => {
                    let mut episodes = api.get_podcast_episodes(podcast.podcastid).await?;
                    for e in &mut episodes {
                        if e.episode_artwork.is_empty() {
                            e.episode_artwork = podcast.artworkurl.clone();
                        }
                    }
                    episodes
                }
            };
            Ok::<_, pinepods_core::api::ApiError>(episodes)
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |page, cx| {
                page.episodes = match result {
                    Ok(Ok(episodes)) => {
                        page.arrived = Some(std::time::Instant::now());
                        Loadable::Ready(episodes)
                    }
                    Ok(Err(e)) => Loadable::Failed(e.to_string().into()),
                    Err(e) => Loadable::Failed(e.to_string().into()),
                };
                cx.notify();
            })
            .ok();
        }));
    }

    fn changed(&mut self, id: i64, change: Change, cx: &mut Context<Self>) {
        if let Loadable::Ready(episodes) = &mut self.episodes {
            if matches!(self.source, Source::Queue) && change == Change::QueueTop {
                if let Some(from) = episodes.iter().position(|e| e.episode_id == id) {
                    let episode = episodes.remove(from);
                    episodes.insert(0, episode);
                }
            } else if self.source.drops(change) {
                episodes.retain(|e| e.episode_id != id);
            } else if let Some(episode) = episodes.iter_mut().find(|e| e.episode_id == id) {
                episode_row::apply_change(episode, change);
            }
            cx.notify();
        }
    }

    /// Moves a queued episode from `from` to `to` and saves the new order.
    fn move_queued(&mut self, from: usize, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Loadable::Ready(episodes) = &mut self.episodes else {
            return;
        };
        if from == to || from >= episodes.len() || to >= episodes.len() {
            return;
        }
        let episode = episodes.remove(from);
        episodes.insert(to, episode);
        let order: Vec<_> = episodes.iter().map(|e| e.key()).collect();
        cx.notify();
        let api = cx.global::<Session>().api();
        let request = runtime::spawn(async move { api.reorder_queue(&order).await });
        cx.spawn_in(window, async move |this, cx| {
            let result = request
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            if let Err(e) = result {
                this.update_in(cx, |page, window, cx| {
                    window.push_notification(
                        Notification::error(e).title(t(cx, "common.something_went_wrong")),
                        cx,
                    );
                    page.reload(cx);
                })
                .ok();
            }
        })
        .detach();
    }

    fn clear_queue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let page = page.clone();
            alert
                .confirm()
                .title(t(cx, "queue.clear_title"))
                .description(t(cx, "queue.clear_body"))
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(t(cx, "queue.clear"))
                        .ok_variant(ButtonVariant::Danger)
                        .cancel_text(t(cx, "common.cancel")),
                )
                .on_ok(move |_, window, cx| {
                    let api = cx.global::<Session>().api();
                    let request = runtime::spawn(async move { api.clear_queue().await });
                    let page = page.clone();
                    window
                        .spawn(cx, async move |cx| {
                            let result = request
                                .await
                                .map_err(|e| e.to_string())
                                .and_then(|r| r.map_err(|e| e.to_string()));
                            cx.update(|window, cx| match result {
                                Ok(()) => {
                                    page.update(cx, |page, cx| {
                                        page.episodes = Loadable::Ready(Vec::new());
                                        cx.notify();
                                    })
                                    .ok();
                                }
                                Err(e) => window.push_notification(
                                    Notification::error(e)
                                        .title(t(cx, "common.something_went_wrong")),
                                    cx,
                                ),
                            })
                            .ok();
                        })
                        .detach();
                    true
                })
        });
    }

    fn header(&self, count: Option<usize>, cx: &mut Context<Self>) -> AnyElement {
        match &self.source {
            Source::Podcast(podcast) => {
                let wash = crate::art_colors::wash(&podcast.artworkurl, cx);
                let accent = crate::art_colors::accent(&podcast.artworkurl, cx);
                podcast_header(podcast, count, wash, accent, cx)
            }
            Source::Playlist(playlist) => playlist_header(playlist, count, cx),
            source => page_header(t(cx, source.title_key()), cx)
                .when_some(count.filter(|c| *c > 0), |row, count| {
                    row.child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(tn(cx, "common.episode_count", count as i64)),
                    )
                })
                .child(div().flex_1())
                .when(
                    matches!(source, Source::Queue) && count.is_some_and(|c| c > 0),
                    |row| {
                        row.child(
                            Button::new("clear-queue")
                                .icon(Ph::Trash)
                                .label(t(cx, "queue.clear"))
                                .ghost()
                                .small()
                                .on_click(
                                    cx.listener(|page, _, window, cx| page.clear_queue(window, cx)),
                                ),
                        )
                    },
                )
                .child(
                    Button::new("refresh")
                        .icon(Ph::ArrowsClockwise)
                        .ghost()
                        .small()
                        .tooltip(t(cx, "common.refresh"))
                        .on_click(cx.listener(|page, _, _, cx| page.reload(cx))),
                )
                .into_any_element(),
        }
    }
}

fn playlist_header(playlist: &Playlist, count: Option<usize>, cx: &App) -> AnyElement {
    let accent = crate::theme::accent(cx);
    h_flex()
        .w_full()
        .gap_4()
        .pb_4()
        .child(
            div()
                .size(px(56.))
                .flex_shrink_0()
                .rounded(cx.theme().radius_lg)
                .flex()
                .items_center()
                .justify_center()
                .bg(accent.opacity(0.15))
                .child(
                    super::playlists::playlist_icon(playlist)
                        .size(px(28.))
                        .text_color(accent),
                ),
        )
        .child(
            v_flex()
                .min_w_0()
                .child(
                    div()
                        .text_2xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(playlist.name.clone()),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .truncate()
                        .child(match count {
                            Some(count) if playlist.description.is_empty() => {
                                tn(cx, "common.episode_count", count as i64)
                            }
                            _ => playlist.description.clone().into(),
                        }),
                ),
        )
        .into_any_element()
}

fn podcast_header(
    podcast: &Podcast,
    count: Option<usize>,
    wash: Option<Hsla>,
    accent: Option<Hsla>,
    cx: &App,
) -> AnyElement {
    let description = crate::ui::plain_text(&podcast.description);
    let count = count.unwrap_or(podcast.episodecount as usize);
    let accent = accent.unwrap_or_else(|| crate::theme::accent(cx));
    let header = h_flex()
        .w_full()
        .items_start()
        .gap_6()
        .child(crate::ui::cover(
            ("podcast-hero", podcast.podcastid as u64),
            &podcast.artworkurl,
            px(168.),
            cx,
        ))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .text_3xl()
                        .font_weight(FontWeight::BOLD)
                        .line_clamp(2)
                        .child(podcast.podcastname.clone()),
                )
                .when(!podcast.author.is_empty(), |col| {
                    col.child(div().text_color(accent).child(podcast.author.clone()))
                })
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(tn(cx, "common.episode_count", count as i64)),
                )
                .when(!description.is_empty(), |col| {
                    col.child(
                        div()
                            .pt_2()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .line_clamp(4)
                            .child(description),
                    )
                })
                .child(podcast_actions(podcast, cx)),
        );
    div()
        .pb_4()
        .child(crate::ui::hero_backdrop(wash, cx.theme()).child(header))
        .into_any_element()
}

fn podcast_actions(podcast: &Podcast, cx: &App) -> impl IntoElement {
    let website = podcast.websiteurl.trim().to_string();
    let target = podcast.clone();
    h_flex()
        .gap_2()
        .pt_3()
        .when(!website.is_empty(), |row| {
            row.child(
                Button::new("website")
                    .icon(Ph::Globe)
                    .label(t(cx, "podcast.website"))
                    .outline()
                    .small()
                    .on_click(move |_, _, cx| cx.open_url(&website)),
            )
        })
        .child(
            Button::new("unsubscribe")
                .icon(Ph::XCircle)
                .label(t(cx, "podcast.unsubscribe"))
                .outline()
                .small()
                .on_click(move |_, window, cx| confirm_unsubscribe(target.clone(), window, cx)),
        )
}

fn confirm_unsubscribe(podcast: Podcast, window: &mut Window, cx: &mut App) {
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let podcast = podcast.clone();
        alert
            .confirm()
            .title(t(cx, "podcast.unsubscribe_title"))
            .description(tf(
                cx,
                "podcast.unsubscribe_body",
                &[("name", &podcast.podcastname)],
            ))
            .button_props(
                DialogButtonProps::default()
                    .ok_text(t(cx, "podcast.unsubscribe"))
                    .ok_variant(ButtonVariant::Danger)
                    .cancel_text(t(cx, "common.cancel")),
            )
            .on_ok(move |_, window, cx| {
                unsubscribe(podcast.clone(), window, cx);
                true
            })
    });
}

fn unsubscribe(podcast: Podcast, window: &mut Window, cx: &mut App) {
    let api = cx.global::<Session>().api();
    let name = podcast.podcastname.clone();
    let request = runtime::spawn(async move { api.remove_podcast(&podcast).await });
    window
        .spawn(cx, async move |cx| {
            let result = request
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            cx.update(|window, cx| match result {
                Ok(()) => {
                    window.push_notification(
                        Notification::success(tf(cx, "podcast.unsubscribed", &[("name", &name)])),
                        cx,
                    );
                    crate::ui::shell::go(crate::ui::shell::Route::Podcasts, window, cx);
                }
                Err(e) => window.push_notification(
                    Notification::error(e).title(t(cx, "common.something_went_wrong")),
                    cx,
                ),
            })
            .ok();
        })
        .detach();
}

/// A queued episode being dragged to a new place.
struct DraggedEpisode {
    from: usize,
    title: SharedString,
}

/// What follows the pointer while dragging.
struct DragPreview(SharedString);

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        h_flex()
            .gap_2()
            .px_3()
            .py_2()
            .max_w(px(360.))
            .rounded(theme.radius_lg)
            .bg(theme.popover)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .text_sm()
            .child(gpui_kit::component::Icon::new(Ph::DotsSixVertical).small())
            .child(div().truncate().child(self.0.clone()))
    }
}

/// A queue row: a handle to drag it by, and a drop target to move others onto.
fn queue_row(
    index: usize,
    episode: &Episode,
    row: EpisodeRow,
    cx: &mut Context<EpisodesPage>,
) -> AnyElement {
    let accent = crate::theme::accent(cx);
    let muted = cx.theme().muted_foreground;
    let dragged = DraggedEpisode {
        from: index,
        title: episode.episode_title.clone().into(),
    };
    h_flex()
        .id(("queued", index))
        .w_full()
        .rounded(cx.theme().radius_lg)
        .drag_over::<DraggedEpisode>(move |style, _, _, _| style.bg(accent.opacity(0.12)))
        .on_drop(
            cx.listener(move |page, dragged: &DraggedEpisode, window, cx| {
                page.move_queued(dragged.from, index, window, cx)
            }),
        )
        .child(
            div()
                .id(("drag", index))
                .flex_shrink_0()
                .px_1()
                .cursor_grab()
                .text_color(muted)
                .on_drag(dragged, |d, _, _, cx| {
                    cx.new(|_| DragPreview(d.title.clone()))
                })
                .child(gpui_kit::component::Icon::new(Ph::DotsSixVertical)),
        )
        .child(div().flex_1().min_w_0().child(row))
        .into_any_element()
}

impl Render for EpisodesPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = match &self.episodes {
            Loadable::Ready(e) => Some(e.len()),
            _ => None,
        };
        let header = self.header(count, cx);
        let body = match &self.episodes {
            Loadable::Loading => crate::ui::skeleton::episode_rows(9, cx),
            Loadable::Failed(message) => failed(message, cx),
            Loadable::Ready(episodes) if episodes.is_empty() => {
                let (icon, title, body) = self.source.empty();
                empty(icon, t(cx, title), t(cx, body), cx)
            }
            Loadable::Ready(episodes) => {
                let page = cx.entity().downgrade();
                let on_changed: episode_row::OnChanged = Rc::new(move |id, change, _, cx| {
                    page.update(cx, |page, cx| page.changed(id, change, cx))
                        .ok();
                });
                let in_podcast = matches!(self.source, Source::Podcast(_));
                let in_queue = matches!(self.source, Source::Queue);
                let playlist = match &self.source {
                    Source::Playlist(p) => Some(p.playlist_id),
                    _ => None,
                };
                uniform_list(
                    "episodes",
                    episodes.len(),
                    cx.processor(move |page, range: std::ops::Range<usize>, _, cx| {
                        let Loadable::Ready(episodes) = &page.episodes else {
                            return Vec::new();
                        };
                        let player = page.player.read(cx);
                        let (current, playing) = (player.current_id(), player.is_playing());
                        let fresh = page
                            .arrived
                            .is_some_and(|t| t.elapsed() < motion::STAGGER_WINDOW);
                        range
                            .filter_map(|i| episodes.get(i).map(|e| (i, e)))
                            .map(|(i, episode)| {
                                let is_current = current == Some(episode.episode_id);
                                let row = EpisodeRow::new(episode.clone())
                                    .current(is_current, playing)
                                    .when(in_podcast, |row| row.hide_podcast())
                                    .playlist(playlist)
                                    .on_changed(on_changed.clone());
                                let row = if in_queue {
                                    queue_row(i, episode, row, cx)
                                } else {
                                    row.into_any_element()
                                };
                                if fresh {
                                    motion::stagger(("row-in", i), i, row)
                                } else {
                                    row
                                }
                            })
                            .collect()
                    }),
                )
                .track_scroll(&self.scroll)
                .size_full()
                .into_any_element()
            }
        };
        if self.embedded {
            return v_flex().size_full().child(body);
        }
        v_flex()
            .size_full()
            .px_8()
            .pt_6()
            .child(header)
            .child(div().flex_1().min_h_0().child(body))
    }
}
