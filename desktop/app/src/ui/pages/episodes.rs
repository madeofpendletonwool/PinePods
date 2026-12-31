//! A page that's a list of episodes: the feed, queue, saved, history, downloads, and a
//! podcast's episodes. Long lists are virtualized.

use crate::ui::Labelled as _;
use std::collections::HashSet;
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
use pinepods_core::api::library::QueueOrder;
use pinepods_core::api::{Collection, CreditedPerson, Episode, EpisodeKey, Playlist, Podcast};

use crate::i18n::{t, tf, tn};
use crate::icons::Ph;
use crate::runtime;
use crate::session::Session;
use crate::ui::actions::{self, Change};
use crate::ui::episode_row::{self, EpisodeRow};
use crate::ui::player::Player;
use crate::ui::{Loadable, empty, failed, motion, page_header, segmented};

use super::episode_filters::{Filter, PlayedOn, Sort, played_on, visible};

#[derive(Debug, Clone)]
pub enum Source {
    Feed,
    Inbox,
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
            Source::Inbox => "nav.inbox",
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
            Source::Inbox => (Ph::Tray, "empty.inbox_title", "empty.inbox_body"),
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
        if matches!(self, Source::Inbox) {
            return !matches!(
                change,
                Change::Unqueue | Change::Unsave | Change::DeleteDownload | Change::MarkUnplayed
            );
        }
        if change == Change::Hide {
            return matches!(
                self,
                Source::Feed | Source::Queue | Source::Podcast(_) | Source::Playlist(_)
            );
        }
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
    /// Ticked episodes, while some are being picked out.
    selected: Option<HashSet<EpisodeKey>>,
    /// Where a Shift-click's run starts.
    anchor: Option<EpisodeKey>,
    /// The podcast's hidden episodes, which its normal list leaves out.
    hidden: Vec<Episode>,
    /// Sort the queue with each podcast's episodes together.
    group_queue: bool,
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
    _follow: Option<Task<()>>,
}

const QUEUE_SETTLES: std::time::Duration = std::time::Duration::from_millis(1500);

impl EpisodesPage {
    pub fn new(source: Source, player: Entity<Player>, cx: &mut Context<Self>) -> Self {
        let mut playing = player.read(cx).current();
        let _observe = cx.observe(&player, move |page: &mut Self, player, cx| {
            cx.notify();
            let now = player.read(cx).current();
            if now != playing {
                playing = now;
                page.follow_queue(cx);
            }
        });
        let mut page = Self {
            source,
            episodes: Loadable::Loading,
            player,
            scroll: UniformListScrollHandle::new(),
            embedded: false,
            arrived: None,
            filter: Filter::All,
            sort: Sort::Newest,
            selected: None,
            anchor: None,
            hidden: Vec::new(),
            group_queue: false,
            search: None,
            shown: Vec::new(),
            people: Vec::new(),
            _task: None,
            _observe,
            _search: None,
            _people: None,
            _follow: None,
        };
        page.load(cx);
        page.load_people(cx);
        cx.observe_global::<crate::ui::shell::LibraryChanged>(|page, cx| page.load(cx))
            .detach();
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

    /// Playing something else moves it up the queue and takes a finished episode out.
    fn follow_queue(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.source, Source::Queue) {
            return;
        }
        self._follow = Some(cx.spawn(async move |this, cx| {
            // The server hears about it as the episode starts.
            cx.background_executor().timer(QUEUE_SETTLES).await;
            let Ok(api) = this.update(cx, |_, cx| cx.global::<Session>().api()) else {
                return;
            };
            let queue = runtime::spawn(async move { api.get_queue().await }).await;
            let Ok(Ok(queue)) = queue else {
                return;
            };
            this.update(cx, |page, cx| {
                page.episodes = Loadable::Ready(queue.into_iter().map(|q| q.episode).collect());
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.load(cx);
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let api = cx.global::<Session>().api();
        let source = self.source.clone();
        let request = runtime::spawn(async move {
            let mut hidden = Vec::new();
            let episodes: Vec<Episode> = match source {
                Source::Inbox => api.http().inbox(None).await?,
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
                    if !podcast.is_youtube {
                        // Servers from before hiding answer with everything.
                        hidden = api
                            .http()
                            .hidden_episodes(podcast.podcastid)
                            .await
                            .unwrap_or_default();
                        hidden.retain(|h| h.hidden);
                    }
                    for e in episodes.iter_mut().chain(&mut hidden) {
                        if e.episode_artwork.is_empty() {
                            e.episode_artwork = podcast.artworkurl.clone();
                        }
                    }
                    episodes
                }
            };
            Ok::<_, pinepods_core::api::ApiError>((episodes, hidden))
        });
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |page, cx| {
                page.episodes = match result {
                    Ok(Ok((episodes, hidden))) => {
                        page.hidden = hidden;
                        if page.hidden.is_empty() && page.filter == Filter::Hidden {
                            page.filter = Filter::All;
                        }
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

    fn changed(&mut self, key: EpisodeKey, change: Change, cx: &mut Context<Self>) {
        if matches!(self.source, Source::Podcast(_)) {
            self.move_hidden(&[key], change);
        }
        if let Loadable::Ready(episodes) = &mut self.episodes {
            if matches!(self.source, Source::Queue) && change == Change::QueueTop {
                if let Some(from) = episodes.iter().position(|e| e.key() == key) {
                    let episode = episodes.remove(from);
                    episodes.insert(0, episode);
                }
            } else if self.source.drops(change) {
                episodes.retain(|e| e.key() != key);
            } else if let Some(episode) = episodes.iter_mut().find(|e| e.key() == key) {
                episode_row::apply_change(episode, change);
            }
            cx.notify();
        }
    }

    /// Hiding moves an episode to the Hidden filter; bringing it back undoes that.
    fn move_hidden(&mut self, keys: &[EpisodeKey], change: Change) {
        let Loadable::Ready(episodes) = &mut self.episodes else {
            return;
        };
        let (from, to) = match change {
            Change::Hide => (episodes, &mut self.hidden),
            Change::Unhide => (&mut self.hidden, episodes),
            _ => {
                for e in self.hidden.iter_mut().filter(|e| keys.contains(&e.key())) {
                    episode_row::apply_change(e, change);
                }
                return;
            }
        };
        let mut i = 0;
        while i < from.len() {
            if keys.contains(&from[i].key()) {
                let mut episode = from.remove(i);
                episode_row::apply_change(&mut episode, change);
                to.push(episode);
            } else {
                i += 1;
            }
        }
        if self.hidden.is_empty() && self.filter == Filter::Hidden {
            self.filter = Filter::All;
        }
    }

    /// The list the filter picks from.
    fn listed(&self) -> &[Episode] {
        match &self.episodes {
            _ if self.filter == Filter::Hidden => &self.hidden,
            Loadable::Ready(episodes) => episodes,
            _ => &[],
        }
    }

    fn select(&mut self, key: EpisodeKey, run: bool, cx: &mut Context<Self>) {
        let order: Vec<EpisodeKey> = self
            .shown
            .iter()
            .filter_map(|i| self.listed().get(*i).map(|e| e.key()))
            .collect();
        let anchor = self.anchor;
        let selected = self.selected.get_or_insert_with(HashSet::new);
        if run {
            selected.extend(run_between(&order, anchor.unwrap_or(key), key));
        } else if !selected.remove(&key) {
            selected.insert(key);
        }
        self.anchor = Some(key);
        cx.notify();
    }

    fn stop_selecting(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self.anchor = None;
        cx.notify();
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        let ids: HashSet<EpisodeKey> = self
            .shown
            .iter()
            .filter_map(|i| self.listed().get(*i).map(|e| e.key()))
            .collect();
        let all = self.selected.as_ref().is_some_and(|s| s.len() == ids.len());
        self.selected = Some(if all { HashSet::new() } else { ids });
        cx.notify();
    }

    fn picked(&self) -> Vec<Episode> {
        let Some(selected) = &self.selected else {
            return Vec::new();
        };
        // In the order shown, so a queue gets them that way.
        self.shown
            .iter()
            .filter_map(|i| self.listed().get(*i))
            .filter(|e| selected.contains(&e.key()))
            .cloned()
            .collect()
    }

    fn change_picked(&mut self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        let episodes = self.picked();
        if episodes.is_empty() {
            return;
        }
        let keys: Vec<EpisodeKey> = episodes.iter().map(|e| e.key()).collect();
        let page = cx.entity().downgrade();
        actions::apply_many(change, episodes, window, cx, move |_, cx| {
            page.update(cx, |page, cx| {
                for key in keys {
                    page.changed(key, change, cx);
                }
                page.stop_selecting(cx);
            })
            .ok();
        });
    }

    fn transcribe_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<i64> = self
            .picked()
            .iter()
            .filter(|e| !e.is_youtube)
            .map(|e| e.episode_id)
            .collect();
        self.stop_selecting(cx);
        let http = crate::ui::request::http(cx);
        crate::ui::request::ask(
            window,
            cx,
            async move { http.transcribe_episodes(&ids).await },
            |(), window, cx| crate::ui::request::notify_done("transcript.many_started", window, cx),
        );
    }

    /// The bar over the list while episodes are being picked out.
    fn selection_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let count = self.selected.as_ref()?.len();
        let none = count == 0;
        let theme = cx.theme().clone();
        let accent = crate::theme::accent(cx);
        let hidden_list = self.filter == Filter::Hidden;
        let action =
            |id: &'static str, icon: Ph, key: &str, change: Change, cx: &mut Context<Self>| {
                Button::new(id)
                    .icon(icon)
                    .label(t(cx, key))
                    .ghost()
                    .small()
                    .disabled(none)
                    .on_click(cx.listener(move |page, _, window, cx| {
                        page.change_picked(change, window, cx)
                    }))
            };
        let mut bar = h_flex()
            .w_full()
            .flex_wrap()
            .gap_1()
            .px_3()
            .py_2()
            .mb_3()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(accent.opacity(0.4))
            .bg(accent.opacity(0.08))
            .child(
                Button::new("select-all")
                    .icon(Ph::CheckSquare)
                    .label(tn(cx, "select.count", count as i64))
                    .ghost()
                    .small()
                    .tooltip(t(cx, "select.all"))
                    .on_click(cx.listener(|page, _, _, cx| page.select_all(cx))),
            )
            .child(div().w(px(1.)).h(px(18.)).mx_1().bg(theme.border));
        if matches!(self.source, Source::Inbox) {
            bar = bar.child(action(
                "bulk-inbox",
                Ph::Tray,
                "inbox.remove",
                Change::LeaveInbox,
                cx,
            ));
        }
        bar = if matches!(self.source, Source::Queue) {
            bar.child(action(
                "bulk-unqueue",
                Ph::Queue,
                "episode.remove_from_queue",
                Change::Unqueue,
                cx,
            ))
        } else {
            bar.child(action(
                "bulk-queue",
                Ph::Queue,
                "episode.add_to_queue",
                Change::Queue,
                cx,
            ))
        };
        bar = if matches!(self.source, Source::Saved) {
            bar.child(action(
                "bulk-unsave",
                Ph::BookmarkSimple,
                "episode.unsave",
                Change::Unsave,
                cx,
            ))
        } else {
            bar.child(action(
                "bulk-save",
                Ph::BookmarkSimple,
                "episode.save",
                Change::Save,
                cx,
            ))
        };
        bar = bar.child(action(
            "bulk-played",
            Ph::CheckCircle,
            "episode.mark_played",
            Change::MarkPlayed,
            cx,
        ));
        let page = cx.entity().downgrade();
        let server = matches!(self.source, Source::Downloads);
        let transcribe = crate::ui::episode_edit::ai(cx).transcription_ready;
        let more = Button::new("bulk-more")
            .icon(Ph::DotsThree)
            .ghost()
            .small()
            .disabled(none)
            .labelled(t(cx, "episode.more_actions"))
            .dropdown_menu(move |menu, _, cx| {
                let item = |key: &str, icon: Ph, change: Change| {
                    let page = page.clone();
                    PopupMenuItem::new(t(cx, key))
                        .icon(icon)
                        .on_click(move |_, window, cx| {
                            page.update(cx, |page, cx| page.change_picked(change, window, cx))
                                .ok();
                        })
                };
                let (labels, local) = (page.clone(), page.clone());
                menu.item(item(
                    "episode.mark_unplayed",
                    Ph::ArrowCounterClockwise,
                    Change::MarkUnplayed,
                ))
                .item(
                    PopupMenuItem::new(t(cx, "labels.edit"))
                        .icon(Ph::Tag)
                        .on_click(move |_, window, cx| {
                            let keys = labels
                                .read_with(cx, |page, _| {
                                    page.picked().iter().map(|e| e.key()).collect()
                                })
                                .unwrap_or_default();
                            crate::ui::labels::pick(keys, window, cx)
                        }),
                )
                .separator()
                .item(
                    PopupMenuItem::new(t(cx, "downloads.download"))
                        .icon(Ph::DownloadSimple)
                        .on_click(move |_, window, cx| {
                            let episodes = local
                                .update(cx, |page, cx| {
                                    let picked = page.picked();
                                    page.stop_selecting(cx);
                                    picked
                                })
                                .unwrap_or_default();
                            crate::downloads::download_many(episodes, window, cx)
                        }),
                )
                .item(if server {
                    item(
                        "episode.delete_from_server",
                        Ph::Trash,
                        Change::DeleteDownload,
                    )
                } else {
                    item(
                        "episode.download_to_server",
                        Ph::CloudArrowDown,
                        Change::Download,
                    )
                })
                .when(transcribe, |menu| {
                    let page = page.clone();
                    menu.item(
                        PopupMenuItem::new(t(cx, "transcript.generate"))
                            .icon(Ph::Sparkle)
                            .on_click(move |_, window, cx| {
                                page.update(cx, |page, cx| page.transcribe_picked(window, cx))
                                    .ok();
                            }),
                    )
                })
                .separator()
                .item(if hidden_list {
                    item("episode.unhide", Ph::Eye, Change::Unhide)
                } else {
                    item("episode.hide", Ph::EyeSlash, Change::Hide)
                })
            });
        Some(
            bar.child(more)
                .child(div().flex_1())
                .child(
                    Button::new("select-done")
                        .label(t(cx, "podcast_settings.done"))
                        .ghost()
                        .small()
                        .on_click(cx.listener(|page, _, _, cx| page.stop_selecting(cx))),
                )
                .into_any_element(),
        )
    }

    fn select_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("select")
            .icon(Ph::CheckSquare)
            .ghost()
            .small()
            .labelled(t(cx, "select.start"))
            .on_click(cx.listener(|page, _, _, cx| {
                if page.selected.is_some() {
                    page.stop_selecting(cx);
                } else {
                    page.selected = Some(HashSet::new());
                    cx.notify();
                }
            }))
    }

    /// Puts the queue in a new order, keeping what's playing where it is.
    fn sort_queue(&mut self, order: QueueOrder, window: &mut Window, cx: &mut Context<Self>) {
        let http = crate::ui::request::http(cx);
        let playing = self
            .player
            .read(cx)
            .state()
            .current_episode
            .as_ref()
            .map(|e| e.key());
        let group = self.group_queue && order != QueueOrder::SmartShuffle;
        let before: Vec<Episode> = self.listed().to_vec();
        crate::ui::request::send(
            window,
            cx,
            async move { http.sort_queue(order, group, false, playing).await },
            move |page: &mut Self, result, window, cx| match result {
                Ok(queue) => {
                    page.episodes = Loadable::Ready(queue.into_iter().map(|q| q.episode).collect());
                    page.arrived = Some(std::time::Instant::now());
                    let note = undo_sort(cx.entity().downgrade(), before, cx);
                    window.push_notification(note, cx);
                }
                Err(e) => crate::ui::request::notify_error(e, window, cx),
            },
        );
    }

    fn sort_queue_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let page = cx.entity().downgrade();
        let grouped = self.group_queue;
        Button::new("sort-queue")
            .icon(Ph::Shuffle)
            .label(t(cx, "queue.sort"))
            .ghost()
            .small()
            .dropdown_menu(move |menu, _, cx| {
                let menu = QUEUE_ORDERS.iter().fold(menu, |menu, (order, icon, key)| {
                    let (page, order) = (page.clone(), *order);
                    menu.item(PopupMenuItem::new(t(cx, key)).icon(*icon).on_click(
                        move |_, window, cx| {
                            page.update(cx, |page, cx| page.sort_queue(order, window, cx))
                                .ok();
                        },
                    ))
                });
                let page = page.clone();
                menu.separator().item(
                    PopupMenuItem::new(t(cx, "queue.group"))
                        .checked(grouped)
                        .on_click(move |_, window, cx| {
                            page.update(cx, |page, cx| {
                                page.group_queue = !page.group_queue;
                                if page.group_queue {
                                    page.sort_queue(QueueOrder::Current, window, cx);
                                }
                                cx.notify();
                            })
                            .ok();
                        }),
                )
            })
    }

    fn clear_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let page = page.clone();
            alert
                .confirm()
                .title(t(cx, "inbox.clear_title"))
                .description(t(cx, "inbox.clear_body"))
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(t(cx, "inbox.clear"))
                        .cancel_text(t(cx, "common.cancel")),
                )
                .on_ok(move |_, window, cx| {
                    let http = crate::ui::request::http(cx);
                    let page = page.clone();
                    crate::ui::request::ask(
                        window,
                        cx,
                        async move { http.clear_inbox().await },
                        move |_, _, cx| {
                            page.update(cx, |page, cx| {
                                page.episodes = Loadable::Ready(Vec::new());
                                cx.notify();
                            })
                            .ok();
                            crate::ui::shell::inbox_changed(cx);
                        },
                    );
                    true
                })
        });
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
        // Hidden only where there's something behind it.
        let filters: Vec<Filter> = Filter::ALL
            .into_iter()
            .chain((!self.hidden.is_empty()).then_some(Filter::Hidden))
            .collect();
        segmented(
            "episode-filter",
            filters.iter().map(|f| t(cx, f.label_key())).collect(),
            filters.iter().position(|f| *f == self.filter).unwrap_or(0),
            cx.listener(move |page, index: &usize, _, cx| {
                page.filter = filters[*index];
                page.selected = None;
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
            .child(self.select_button(cx))
            .child(
                Button::new("mark-all-played")
                    .icon(Ph::CheckCircle)
                    .label(t(cx, "filters.mark_all_played"))
                    .ghost()
                    .small()
                    .disabled(unplayed == 0)
                    .on_click(cx.listener(|page, _, window, cx| {
                        let Source::Podcast(podcast) = &page.source else {
                            return;
                        };
                        if podcast.is_youtube {
                            page.mark_all_played(window, cx)
                        } else {
                            crate::ui::complete::open((**podcast).clone(), window, cx)
                        }
                    })),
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
                            .child(match self.time_left(cx) {
                                Some(left) => {
                                    format!(
                                        "{} · {left}",
                                        tn(cx, "common.episode_count", count as i64)
                                    )
                                }
                                None => tn(cx, "common.episode_count", count as i64).to_string(),
                            }),
                    )
                })
                .child(div().flex_1())
                .when(matches!(source, Source::Feed), |row| {
                    row.child(self.filter_tabs(cx))
                })
                .when(
                    matches!(source, Source::Queue) && count.is_some_and(|c| c > 0),
                    |row| {
                        row.child(self.sort_queue_button(cx)).child(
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
                .when(
                    matches!(source, Source::Inbox) && count.is_some_and(|c| c > 0),
                    |row| {
                        row.child(
                            Button::new("clear-inbox")
                                .icon(Ph::CheckCircle)
                                .label(t(cx, "inbox.clear"))
                                .ghost()
                                .small()
                                .on_click(
                                    cx.listener(|page, _, window, cx| page.clear_inbox(window, cx)),
                                ),
                        )
                    },
                )
                .when(count.is_some_and(|c| c > 0), |row| {
                    row.child(self.select_button(cx))
                })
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

    /// How much listening the queue still holds, at normal speed.
    fn time_left(&self, cx: &App) -> Option<SharedString> {
        if !matches!(self.source, Source::Queue) {
            return None;
        }
        let left = crate::ui::length(seconds_left(self.listed()), cx)?;
        Some(tf(cx, "queue.time_left", &[("time", &left)]))
    }
}

/// The orders the queue can be put in.
const QUEUE_ORDERS: &[(QueueOrder, Ph, &str)] = &[
    (QueueOrder::Shuffle, Ph::Shuffle, "queue.shuffle"),
    (
        QueueOrder::SmartShuffle,
        Ph::ShuffleAngular,
        "queue.smart_shuffle",
    ),
    (QueueOrder::DateDesc, Ph::SortDescending, "filters.newest"),
    (QueueOrder::DateAsc, Ph::SortAscending, "filters.oldest"),
    (QueueOrder::DurationAsc, Ph::Clock, "filters.shortest"),
    (QueueOrder::DurationDesc, Ph::Clock, "filters.longest"),
    (QueueOrder::Priority, Ph::Star, "queue.by_priority"),
];

fn seconds_left(episodes: &[Episode]) -> i64 {
    episodes
        .iter()
        .filter(|e| !e.completed)
        .map(|e| (e.episode_duration - e.listen_duration.unwrap_or(0)).max(0))
        .sum()
}

/// The ids from `a` to `b` in a list's order, whichever comes first.
fn run_between<T: Copy + PartialEq>(order: &[T], a: T, b: T) -> Vec<T> {
    let at = |id| order.iter().position(|x| *x == id);
    match (at(a), at(b)) {
        (Some(a), Some(b)) => order[a.min(b)..=a.max(b)].to_vec(),
        _ => vec![b],
    }
}

/// "Queue sorted", with a button that puts the old order back.
fn undo_sort(page: WeakEntity<EpisodesPage>, before: Vec<Episode>, cx: &App) -> Notification {
    Notification::success(t(cx, "queue.sorted"))
        .action(move |_, _, cx| {
            let (page, before) = (page.clone(), before.clone());
            Button::new("undo-sort")
                .label(t(cx, "common.undo"))
                .small()
                .on_click(cx.listener(move |note: &mut Notification, _, window, cx| {
                    note.dismiss(window, cx);
                    let order: Vec<_> = before.iter().map(|e| e.key()).collect();
                    let api = cx.global::<Session>().api();
                    let (page, before) = (page.clone(), before.clone());
                    crate::ui::request::ask(
                        window,
                        cx,
                        async move { api.reorder_queue(&order).await },
                        move |(), _, cx| {
                            page.update(cx, |page, cx| {
                                page.episodes = Loadable::Ready(before);
                                cx.notify();
                            })
                            .ok();
                        },
                    );
                }))
        })
        .autohide(true)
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
        .child(div().flex_1())
        .when(!playlist.is_system_playlist, |row| {
            let (edited, deleted) = (playlist.clone(), playlist.clone());
            row.child(
                Button::new("edit-playlist")
                    .icon(Ph::PencilSimple)
                    .label(t(cx, "menu.edit"))
                    .outline()
                    .small()
                    .on_click(move |_, window, cx| {
                        crate::ui::playlist_edit::open(Some(edited.clone()), window, cx)
                    }),
            )
            .child(
                Button::new("delete-playlist")
                    .icon(Ph::Trash)
                    .ghost()
                    .small()
                    .labelled(t(cx, "playlist_edit.delete"))
                    .on_click(move |_, window, cx| {
                        crate::ui::playlist_edit::confirm_delete(deleted.clone(), window, cx)
                    }),
            )
        })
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
                .child(crate::ui::podcast_menu::actions(podcast, cx)),
        );
    div()
        .pb_4()
        .child(crate::ui::hero_backdrop(wash, cx.theme()).child(header))
        .into_any_element()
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
        if matches!(self.episodes, Loadable::Ready(_)) {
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
            self.shown = visible(self.listed(), filter, sort, &query);
        }
        let header = self.header(count, cx);
        let toolbar =
            (self.searchable() && count.is_some_and(|c| c > 0)).then(|| self.podcast_toolbar(cx));
        let body = match &self.episodes {
            Loadable::Loading => crate::ui::skeleton::episode_rows(9, cx),
            Loadable::Failed(message) => failed(message, cx),
            Loadable::Ready(episodes) if episodes.is_empty() && self.hidden.is_empty() => {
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
                let on_changed: episode_row::OnChanged = Rc::new(move |key, change, _, cx| {
                    page.update(cx, |page, cx| page.changed(key, change, cx))
                        .ok();
                });
                let page = cx.entity().downgrade();
                let on_select: episode_row::OnSelect = Rc::new(move |key, run, _, cx| {
                    page.update(cx, |page, cx| page.select(key, run, cx)).ok();
                });
                let in_podcast = matches!(self.source, Source::Podcast(_));
                let in_inbox = matches!(self.source, Source::Inbox);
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
                        let episodes = page.listed();
                        let player = page.player.read(cx);
                        let (current, playing) = (player.current(), player.is_playing());
                        let fresh = page
                            .arrived
                            .is_some_and(|t| t.elapsed() < motion::STAGGER_WINDOW);
                        range
                            .filter_map(|i| {
                                let index = *page.shown.get(i)?;
                                episodes.get(index).map(|e| (index, e))
                            })
                            .map(|(i, episode)| {
                                let is_current = current == Some(episode.key());
                                let note = in_history
                                    .then(|| played_note(episode, today, cx))
                                    .flatten();
                                let row = EpisodeRow::new(episode.clone())
                                    .current(is_current, playing)
                                    .when(in_podcast, |row| row.hide_podcast())
                                    .when(in_inbox, |row| row.in_inbox())
                                    .selectable(
                                        page.selected.as_ref().map(|s| s.contains(&episode.key())),
                                        on_select.clone(),
                                    )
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
        let selection = self.selection_bar(cx);
        if self.embedded {
            return v_flex()
                .size_full()
                .children(selection)
                .child(div().flex_1().min_h_0().child(body));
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
            .children(selection)
            .child(div().flex_1().min_h_0().child(body))
    }
}

/// "Played today", "Played yesterday" or "Played Nov 3", for a history row.
fn played_note(episode: &Episode, today: chrono::NaiveDate, cx: &App) -> Option<SharedString> {
    let played = played_on(episode.listen_date.as_deref()?, today)?;
    Some(match played {
        PlayedOn::Today => t(cx, "episode.played_today"),
        PlayedOn::Yesterday => t(cx, "episode.played_yesterday"),
        PlayedOn::Day(day) => tf(cx, "episode.played_on", &[("date", &crate::ui::day(day))]),
    })
}

#[cfg(test)]
mod tests {
    use super::{Change, Source, run_between, seconds_left};
    use pinepods_core::api::Episode;

    #[test]
    fn a_run_goes_either_way() {
        let order = [4, 8, 1, 9];
        assert_eq!(run_between(&order, 8, 9), [8, 1, 9]);
        assert_eq!(run_between(&order, 9, 8), [8, 1, 9]);
        assert_eq!(run_between(&order, 77, 1), [1]);
    }

    #[test]
    fn time_left_counts_what_is_unheard() {
        let episode = |duration, heard, completed| Episode {
            episode_duration: duration,
            listen_duration: Some(heard),
            completed,
            ..Default::default()
        };
        let queue = [
            episode(600, 100, false),
            episode(300, 400, false),
            episode(900, 0, true),
        ];
        assert_eq!(seconds_left(&queue), 500);
    }

    #[test]
    fn hiding_leaves_the_lists_it_should() {
        assert!(Source::Feed.drops(Change::Hide));
        assert!(Source::Queue.drops(Change::Hide));
        assert!(!Source::Saved.drops(Change::Hide));
        assert!(!Source::History.drops(Change::Hide));
        assert!(Source::Inbox.drops(Change::Queue));
        assert!(!Source::Inbox.drops(Change::MarkUnplayed));
    }
}
