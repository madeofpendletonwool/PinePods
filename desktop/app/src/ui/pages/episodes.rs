//! A page that's a list of episodes: the feed, queue, saved, history, downloads, and a
//! podcast's episodes. Long lists are virtualized.

use crate::ui::Labelled as _;
use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::dialog::DialogButtonProps;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::{Collection, CreditedPerson, Episode, Playlist, Podcast};

use crate::i18n::{t, tf, tn};
use crate::icons::Ph;
use crate::runtime;
use crate::session::Session;
use crate::ui::actions::Change;
use crate::ui::episode_row::{self, EpisodeRow};
use crate::ui::player::Player;
use crate::ui::{Loadable, empty, failed, motion, page_header, segmented};

use super::episode_filters::{Filter, PlayedOn, Sort, played_on, visible};

#[derive(Debug, Clone)]
pub enum Source {
    Feed,
    Queue,
    Saved,
    History,
    Downloads,
    Podcast(Box<Podcast>),
    Playlist(Box<Playlist>),
    Collection(Box<Collection>),
}

impl Source {
    fn title_key(&self) -> &'static str {
        match self {
            Source::Feed => "nav.feed",
            Source::Queue => "nav.queue",
            Source::Saved => "nav.saved",
            Source::History => "nav.history",
            Source::Downloads => "nav.downloads",
            Source::Podcast(_) | Source::Playlist(_) | Source::Collection(_) => "",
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
            Source::Collection(_) => (
                Ph::FolderSimple,
                "collections.empty_collection_title",
                "collections.empty_collection_body",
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
        ) || matches!((self, change), (Source::Collection(c), Change::Unsave) if c.is_default)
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
    filter: Filter,
    sort: Sort,
    /// Words to find in titles, on a podcast's page. Made on first render, which
    /// has the window an input needs.
    search: Option<Entity<InputState>>,
    /// The episodes shown, as indexes into `episodes`, after filtering and sorting.
    shown: Vec<usize>,
    /// Hosts and regulars, on a podcast's page.
    people: Vec<CreditedPerson>,
    _task: Option<Task<()>>,
    _observe: Subscription,
    _search: Option<Subscription>,
    _people: Option<Task<()>>,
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
            filter: Filter::All,
            sort: Sort::Newest,
            search: None,
            shown: Vec::new(),
            people: Vec::new(),
            _task: None,
            _observe,
            _search: None,
            _people: None,
        };
        page.load(cx);
        page.load_people(cx);
        page
    }

    pub fn hide_header(&mut self) {
        self.embedded = true;
    }

    fn load_people(&mut self, cx: &mut Context<Self>) {
        let Source::Podcast(podcast) = &self.source else {
            return;
        };
        if podcast.is_youtube {
            return;
        }
        let api = cx.global::<Session>().api();
        let id = podcast.podcastid;
        let request = runtime::spawn(async move { api.get_podcast_people(id).await });
        self._people = Some(cx.spawn(async move |this, cx| {
            if let Ok(Ok(credits)) = request.await {
                this.update(cx, |page, cx| {
                    page.people = credits.people;
                    cx.notify();
                })
                .ok();
            }
        }));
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
                Source::Collection(collection) => {
                    api.get_collection_episodes(collection.collection_id)
                        .await?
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

    /// Which lists get the played filter, and which the search and sort.
    fn filterable(&self) -> bool {
        matches!(self.source, Source::Feed | Source::Podcast(_))
    }

    fn searchable(&self) -> bool {
        matches!(self.source, Source::Podcast(_))
    }

    fn ensure_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.is_some() || !self.searchable() {
            return;
        }
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(t(cx, "filters.search_episodes")));
        self._search = Some(cx.subscribe_in(&search, window, |page, _, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                page.scroll.scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            }
        }));
        self.search = Some(search);
    }

    fn filter_tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        segmented(
            "episode-filter",
            Filter::ALL.iter().map(|f| t(cx, f.label_key())).collect(),
            Filter::ALL
                .iter()
                .position(|f| *f == self.filter)
                .unwrap_or(0),
            cx.listener(|page, index: &usize, _, cx| {
                page.filter = Filter::ALL[*index];
                page.scroll.scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            }),
            cx,
        )
    }

    /// Search, filter, sort and "mark all played", above a podcast's episodes.
    fn podcast_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let sort = self.sort;
        let page = cx.entity().downgrade();
        let unplayed = match &self.episodes {
            Loadable::Ready(episodes) => episodes.iter().filter(|e| !e.completed).count(),
            _ => 0,
        };
        h_flex()
            .w_full()
            .gap_3()
            .pb_3()
            .children(self.search.as_ref().map(|search| {
                div().w(px(260.)).child(
                    Input::new(search)
                        .small()
                        .prefix(gpui_kit::component::Icon::new(Ph::MagnifyingGlass).small())
                        .cleanable(true),
                )
            }))
            .child(self.filter_tabs(cx))
            .child(div().flex_1())
            .child(
                Button::new("sort")
                    .icon(Ph::SortAscending)
                    .label(t(cx, sort.label_key()))
                    .ghost()
                    .small()
                    .dropdown_menu(move |menu, _, cx| {
                        Sort::ALL.iter().fold(menu, |menu, choice| {
                            let page = page.clone();
                            let choice = *choice;
                            menu.item(
                                PopupMenuItem::new(t(cx, choice.label_key()))
                                    .checked(choice == sort)
                                    .on_click(move |_, _, cx| {
                                        page.update(cx, |page, cx| {
                                            page.sort = choice;
                                            page.scroll.scroll_to_item(0, ScrollStrategy::Top);
                                            cx.notify();
                                        })
                                        .ok();
                                    }),
                            )
                        })
                    }),
            )
            .child(
                Button::new("mark-all-played")
                    .icon(Ph::CheckCircle)
                    .label(t(cx, "filters.mark_all_played"))
                    .ghost()
                    .small()
                    .disabled(unplayed == 0)
                    .on_click(cx.listener(|page, _, window, cx| page.mark_all_played(window, cx))),
            )
            .into_any_element()
    }

    fn mark_all_played(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Source::Podcast(podcast), Loadable::Ready(episodes)) = (&self.source, &self.episodes)
        else {
            return;
        };
        let ids: Vec<i64> = episodes
            .iter()
            .filter(|e| !e.completed)
            .map(|e| e.episode_id)
            .collect();
        let is_youtube = podcast.is_youtube;
        let name = podcast.podcastname.clone();
        let count = ids.len() as i64;
        let page = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let ids = ids.clone();
            let page = page.clone();
            alert
                .confirm()
                .title(t(cx, "filters.mark_all_played_title"))
                .description(tf(
                    cx,
                    "filters.mark_all_played_body",
                    &[("count", &count), ("name", &name)],
                ))
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(t(cx, "filters.mark_all_played"))
                        .cancel_text(t(cx, "common.cancel")),
                )
                .on_ok(move |_, window, cx| {
                    let api = cx.global::<Session>().api();
                    let sent = ids.clone();
                    let request =
                        runtime::spawn(
                            async move { api.mark_all_completed(&sent, is_youtube).await },
                        );
                    let (ids, page) = (ids.clone(), page.clone());
                    window
                        .spawn(cx, async move |cx| {
                            let result = request
                                .await
                                .map_err(|e| e.to_string())
                                .and_then(|r| r.map_err(|e| e.to_string()));
                            cx.update(|window, cx| match result {
                                Ok(()) => {
                                    page.update(cx, |page, cx| {
                                        if let Loadable::Ready(episodes) = &mut page.episodes {
                                            for e in episodes.iter_mut() {
                                                if ids.contains(&e.episode_id) {
                                                    e.completed = true;
                                                }
                                            }
                                        }
                                        cx.notify();
                                    })
                                    .ok();
                                    window.push_notification(
                                        Notification::success(t(cx, "filters.marked_all_played")),
                                        cx,
                                    );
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

    fn collection_header(
        &self,
        collection: &Collection,
        count: Option<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let page = cx.entity().downgrade();
        let renamed: crate::ui::collections::OnEdited = Rc::new(move |collection, _, cx| {
            page.update(cx, |page, cx| {
                page.source = Source::Collection(Box::new(collection));
                cx.notify();
            })
            .ok();
        });
        super::collections::collection_header(collection, count, renamed, cx)
    }

    fn header(&self, count: Option<usize>, cx: &mut Context<Self>) -> AnyElement {
        match &self.source {
            Source::Podcast(podcast) => {
                let wash = crate::art_colors::wash(&podcast.artworkurl, cx);
                let accent = crate::art_colors::accent(&podcast.artworkurl, cx);
                podcast_header(podcast, count, wash, accent, cx)
            }
            Source::Playlist(playlist) => playlist_header(playlist, count, cx),
            Source::Collection(collection) => self.collection_header(collection, count, cx),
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
                .when(matches!(source, Source::Feed), |row| {
                    row.child(self.filter_tabs(cx))
                })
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
                        .labelled(t(cx, "common.refresh"))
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
        .child({
            let podcast = podcast.clone();
            Button::new("podcast-settings")
                .icon(Ph::SlidersHorizontal)
                .label(t(cx, "podcast_settings.open"))
                .outline()
                .small()
                .on_click(move |_, window, cx| {
                    crate::ui::podcast_settings::open(podcast.clone(), window, cx)
                })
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_search(window, cx);
        let count = match &self.episodes {
            Loadable::Ready(e) => Some(e.len()),
            _ => None,
        };
        if let Loadable::Ready(episodes) = &self.episodes {
            let query = self
                .search
                .as_ref()
                .map(|s| s.read(cx).value().to_string())
                .unwrap_or_default();
            let filter = if self.filterable() {
                self.filter
            } else {
                Filter::All
            };
            let sort = self.searchable().then_some(self.sort);
            self.shown = visible(episodes, filter, sort, &query);
        }
        let header = self.header(count, cx);
        let toolbar =
            (self.searchable() && count.is_some_and(|c| c > 0)).then(|| self.podcast_toolbar(cx));
        let body = match &self.episodes {
            Loadable::Loading => crate::ui::skeleton::episode_rows(9, cx),
            Loadable::Failed(message) => failed(message, cx),
            Loadable::Ready(episodes) if episodes.is_empty() => {
                let (icon, title, body) = self.source.empty();
                empty(icon, t(cx, title), t(cx, body), cx)
            }
            Loadable::Ready(_) if self.shown.is_empty() => empty(
                Ph::Funnel,
                t(cx, "filters.no_matches_title"),
                t(cx, "filters.no_matches_body"),
                cx,
            ),
            Loadable::Ready(_) => {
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
                let in_history = matches!(self.source, Source::History);
                let today = chrono::Local::now().date_naive();
                uniform_list(
                    "episodes",
                    self.shown.len(),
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
                            .filter_map(|i| {
                                let index = *page.shown.get(i)?;
                                episodes.get(index).map(|e| (index, e))
                            })
                            .map(|(i, episode)| {
                                let is_current = current == Some(episode.episode_id);
                                let note = in_history
                                    .then(|| played_note(episode, today, cx))
                                    .flatten();
                                let row = EpisodeRow::new(episode.clone())
                                    .current(is_current, playing)
                                    .when(in_podcast, |row| row.hide_podcast())
                                    .playlist(playlist)
                                    .note(note)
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
            .children(
                crate::ui::people::people_row("podcast-person", &self.people, 8, cx)
                    .map(|row| div().pb_4().child(row)),
            )
            .children(toolbar)
            .child(div().flex_1().min_h_0().child(body))
    }
}

/// "Played today", "Played yesterday" or "Played Nov 3", for a history row.
fn played_note(episode: &Episode, today: chrono::NaiveDate, cx: &App) -> Option<SharedString> {
    let played = played_on(episode.listen_date.as_deref()?, today)?;
    Some(match played {
        PlayedOn::Today => t(cx, "episode.played_today"),
        PlayedOn::Yesterday => t(cx, "episode.played_yesterday"),
        PlayedOn::Day(day) => tf(
            cx,
            "episode.played_on",
            &[("date", &day.format("%b %-d, %Y"))],
        ),
    })
}
