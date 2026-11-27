//! A page that's a list of episodes: the feed, queue, saved, history, downloads, and a
//! podcast's episodes. Long lists are virtualized.

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::{Episode, Podcast};

use crate::i18n::{t, tf};
use crate::icons::Ph;
use crate::runtime;
use crate::session::Session;
use crate::ui::actions::Change;
use crate::ui::episode_row::{self, EpisodeRow};
use crate::ui::player::Player;
use crate::ui::{Loadable, empty, failed, loading, page_header};

#[derive(Debug, Clone)]
pub enum Source {
    Feed,
    Queue,
    Saved,
    History,
    Downloads,
    Podcast(Box<Podcast>),
}

impl Source {
    fn title_key(&self) -> &'static str {
        match self {
            Source::Feed => "nav.feed",
            Source::Queue => "nav.queue",
            Source::Saved => "nav.saved",
            Source::History => "nav.history",
            Source::Downloads => "nav.downloads",
            Source::Podcast(_) => "",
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
            _task: None,
            _observe,
        };
        page.load(cx);
        page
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
                    Ok(Ok(episodes)) => Loadable::Ready(episodes),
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
            if self.source.drops(change) {
                episodes.retain(|e| e.episode_id != id);
            } else if let Some(episode) = episodes.iter_mut().find(|e| e.episode_id == id) {
                episode_row::apply_change(episode, change);
            }
            cx.notify();
        }
    }

    fn header(&self, count: Option<usize>, cx: &mut Context<Self>) -> AnyElement {
        match &self.source {
            Source::Podcast(podcast) => podcast_header(podcast, count, cx),
            source => page_header(t(cx, source.title_key()), cx)
                .when_some(count.filter(|c| *c > 0), |row, count| {
                    row.child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(tf(cx, "common.episode_count", &[("count", &count)])),
                    )
                })
                .child(div().flex_1())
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

fn podcast_header(podcast: &Podcast, count: Option<usize>, cx: &App) -> AnyElement {
    let description = crate::ui::plain_text(&podcast.description);
    let count = count.unwrap_or(podcast.episodecount as usize);
    h_flex()
        .w_full()
        .items_start()
        .gap_6()
        .pb_6()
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
                    col.child(
                        div()
                            .text_color(crate::theme::accent(cx))
                            .child(podcast.author.clone()),
                    )
                })
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(tf(cx, "common.episode_count", &[("count", &count)])),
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
                }),
        )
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
            Loadable::Loading => loading(cx),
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
                uniform_list(
                    "episodes",
                    episodes.len(),
                    cx.processor(move |page, range: std::ops::Range<usize>, _, cx| {
                        let Loadable::Ready(episodes) = &page.episodes else {
                            return Vec::new();
                        };
                        let player = page.player.read(cx);
                        let (current, playing) = (player.current_id(), player.is_playing());
                        range
                            .filter_map(|i| episodes.get(i))
                            .map(|episode| {
                                let is_current = current == Some(episode.episode_id);
                                EpisodeRow::new(episode.clone())
                                    .current(is_current, playing)
                                    .when(in_podcast, |row| row.hide_podcast())
                                    .on_changed(on_changed.clone())
                            })
                            .collect()
                    }),
                )
                .track_scroll(&self.scroll)
                .size_full()
                .into_any_element()
            }
        };
        v_flex()
            .size_full()
            .px_8()
            .pt_6()
            .child(header)
            .child(div().flex_1().min_h_0().child(body))
    }
}
