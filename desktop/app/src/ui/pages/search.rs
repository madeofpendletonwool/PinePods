//! Search: episodes in your library, or new podcasts from Podcast Index, iTunes and
//! YouTube to subscribe to.

use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::{Directory, DirectoryPodcast, Episode, Podcast, YouTubeChannel};

use crate::i18n::{t, tf, tn};
use crate::icons::{Fill, Ph};
use crate::runtime;
use crate::session::Session;
use crate::ui::episode_row::{self, EpisodeRow};
use crate::ui::shell::{self, Route};
use crate::ui::{Loadable, cover, empty, failed, page_header, segmented};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Scope {
    Library,
    PodcastIndex,
    Itunes,
    YouTube,
}

const SCOPES: [Scope; 4] = [
    Scope::Library,
    Scope::PodcastIndex,
    Scope::Itunes,
    Scope::YouTube,
];

impl Scope {
    fn label(self) -> &'static str {
        match self {
            Scope::Library => "search.library",
            Scope::PodcastIndex => "search.podcast_index",
            Scope::Itunes => "search.itunes",
            Scope::YouTube => "search.youtube",
        }
    }
}

enum Results {
    Episodes(Vec<Episode>),
    Podcasts(Vec<DirectoryPodcast>),
    Channels(Vec<YouTubeChannel>),
}

impl Results {
    fn is_empty(&self) -> bool {
        match self {
            Results::Episodes(e) => e.is_empty(),
            Results::Podcasts(p) => p.is_empty(),
            Results::Channels(c) => c.is_empty(),
        }
    }
}

pub struct SearchPage {
    input: Entity<InputState>,
    scope: Scope,
    /// The query each scope's results are for, and the results.
    results: HashMap<Scope, (String, Loadable<Results>)>,
    /// Subscribed podcasts by feed URL, to show which results you already follow.
    subscribed: HashMap<String, Podcast>,
    /// Subscriptions underway, by feed URL or channel id.
    adding: Vec<String>,
    tasks: HashMap<Scope, Task<()>>,
    _subscribed_task: Task<()>,
    _subscription: Subscription,
}

impl SearchPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t(cx, "search.placeholder")));
        // After the shell has taken focus for its shortcuts.
        let focus = input.clone();
        window.defer(cx, move |window, cx| {
            focus.update(cx, |input, cx| input.focus(window, cx))
        });
        let _subscription = cx.subscribe_in(&input, window, |page, _, event, _, cx| {
            if let InputEvent::PressEnter { .. } = event {
                page.search(page.scope, true, cx);
            }
        });
        let mut page = Self {
            input,
            scope: Scope::Library,
            results: HashMap::new(),
            subscribed: HashMap::new(),
            adding: Vec::new(),
            tasks: HashMap::new(),
            _subscribed_task: Task::ready(()),
            _subscription,
        };
        page.load_subscribed(cx);
        page.dev_search(window, cx);
        page
    }

    /// `PINEPODS_SEARCH=itunes:some words` searches on opening, for development and
    /// screenshots. Scopes: library, podcastindex, itunes, youtube.
    fn dev_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(spec) = std::env::var("PINEPODS_SEARCH") else {
            return;
        };
        let (scope, query) = spec.split_once(':').unwrap_or(("library", &spec));
        self.scope = match scope {
            "podcastindex" => Scope::PodcastIndex,
            "itunes" => Scope::Itunes,
            "youtube" => Scope::YouTube,
            _ => Scope::Library,
        };
        let query = query.to_string();
        self.input
            .update(cx, |input, cx| input.set_value(query, window, cx));
        self.search(self.scope, true, cx);
    }

    fn load_subscribed(&mut self, cx: &mut Context<Self>) {
        let api = cx.global::<Session>().api();
        let request = runtime::spawn(async move { api.get_podcasts().await });
        self._subscribed_task = cx.spawn(async move |this, cx| {
            if let Ok(Ok(podcasts)) = request.await {
                this.update(cx, |page, cx| {
                    page.subscribed = podcasts
                        .into_iter()
                        .map(|p| (feed_key(&p.feedurl), p))
                        .collect();
                    cx.notify();
                })
                .ok();
            }
        });
    }

    fn query(&self, cx: &App) -> String {
        self.input.read(cx).value().trim().to_string()
    }

    /// Searches `scope` for what's typed, unless it already has results for it.
    fn search(&mut self, scope: Scope, force: bool, cx: &mut Context<Self>) {
        let query = self.query(cx);
        if query.is_empty() {
            return;
        }
        if !force && self.results.get(&scope).is_some_and(|(q, _)| *q == query) {
            return;
        }
        let api = cx.global::<Session>().api();
        let term = query.clone();
        let request = runtime::spawn(async move {
            let results = match scope {
                Scope::Library => Results::Episodes(
                    api.search(&term)
                        .await?
                        .into_iter()
                        .map(|item| {
                            let mut episode = item.episode;
                            if episode.episode_artwork.is_empty() {
                                episode.episode_artwork = item.artwork_url;
                            }
                            episode
                        })
                        .collect(),
                ),
                Scope::PodcastIndex => {
                    Results::Podcasts(api.search_directory(&term, Directory::PodcastIndex).await?)
                }
                Scope::Itunes => {
                    Results::Podcasts(api.search_directory(&term, Directory::Itunes).await?)
                }
                Scope::YouTube => Results::Channels(api.search_youtube(&term).await?),
            };
            Ok::<_, pinepods_core::api::ApiError>(results)
        });
        self.results
            .insert(scope, (query.clone(), Loadable::Loading));
        let task = cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |page, cx| {
                let loaded = match result {
                    Ok(Ok(results)) => Loadable::Ready(results),
                    Ok(Err(e)) => Loadable::Failed(e.to_string().into()),
                    Err(e) => Loadable::Failed(e.to_string().into()),
                };
                page.results.insert(scope, (query, loaded));
                cx.notify();
            })
            .ok();
        });
        self.tasks.insert(scope, task);
        cx.notify();
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        self.scope = SCOPES[index.min(SCOPES.len() - 1)];
        self.search(self.scope, false, cx);
        cx.notify();
    }

    fn subscribe(
        &mut self,
        podcast: DirectoryPodcast,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = feed_key(&podcast.feed_url);
        if self.adding.contains(&key) {
            return;
        }
        self.adding.push(key.clone());
        cx.notify();
        let api = cx.global::<Session>().api();
        let title = podcast.title.clone();
        let request = runtime::spawn(async move { api.add_podcast(&podcast).await });
        cx.spawn_in(window, async move |this, cx| {
            let result = request
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            this.update_in(cx, |page, window, cx| {
                page.adding.retain(|k| *k != key);
                match result {
                    Ok(_) => {
                        window.push_notification(
                            Notification::success(tf(
                                cx,
                                "search.subscribed_to",
                                &[("name", &title)],
                            )),
                            cx,
                        );
                        page.load_subscribed(cx);
                    }
                    Err(e) => window.push_notification(
                        Notification::error(e).title(t(cx, "common.something_went_wrong")),
                        cx,
                    ),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn subscribe_channel(
        &mut self,
        channel: YouTubeChannel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = channel.channel_id.clone();
        if self.adding.contains(&key) {
            return;
        }
        self.adding.push(key.clone());
        cx.notify();
        let api = cx.global::<Session>().api();
        let request =
            runtime::spawn(async move { api.subscribe_youtube(&channel.channel_id).await });
        let name = key.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = request
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            this.update_in(cx, |page, window, cx| {
                page.adding.retain(|k| *k != name);
                match result {
                    // Channels fetch their videos in the background; they show up in
                    // Podcasts once that's done.
                    Ok(_) => {
                        window.push_notification(
                            Notification::success(t(cx, "search.channel_added")),
                            cx,
                        );
                        page.subscribed_channels_add(name);
                        page.load_subscribed(cx);
                    }
                    Err(e) => window.push_notification(
                        Notification::error(e).title(t(cx, "common.something_went_wrong")),
                        cx,
                    ),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn subscribed_channels_add(&mut self, channel_id: String) {
        self.subscribed.insert(
            channel_id.clone(),
            Podcast {
                feedurl: channel_id,
                is_youtube: true,
                ..Default::default()
            },
        );
    }

    fn podcast_row(
        &self,
        index: usize,
        podcast: &DirectoryPodcast,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let key = feed_key(&podcast.feed_url);
        let followed = self.subscribed.get(&key).cloned();
        let adding = self.adding.contains(&key);
        let description = crate::ui::plain_text(&podcast.description);
        let mut meta: Vec<SharedString> = Vec::new();
        if !podcast.author.is_empty() {
            meta.push(podcast.author.clone().into());
        }
        if podcast.episode_count > 0 {
            meta.push(tn(cx, "common.episode_count", podcast.episode_count));
        }
        let action = match followed.clone() {
            Some(followed) => Button::new(("open", index))
                .icon(Fill(Ph::CheckCircle))
                .label(t(cx, "search.subscribed"))
                .outline()
                .on_click(move |_, window, cx| {
                    shell::go(Route::Podcast(Box::new(followed.clone())), window, cx)
                }),
            None => {
                let target = podcast.clone();
                Button::new(("subscribe", index))
                    .icon(Ph::Plus)
                    .label(t(cx, "search.subscribe"))
                    .primary()
                    .loading(adding)
                    .disabled(adding)
                    .on_click(cx.listener(move |page, _, window, cx| {
                        page.subscribe(target.clone(), window, cx)
                    }))
            }
        };
        h_flex()
            .id(("result", index))
            .w_full()
            .gap_4()
            .p_3()
            .rounded(theme.radius_lg)
            .hover(|row| row.bg(theme.list_hover))
            .when_some(followed, |row, followed| {
                row.cursor_pointer().on_click(move |_, window, cx| {
                    shell::go(Route::Podcast(Box::new(followed.clone())), window, cx)
                })
            })
            .child(cover(("result-art", index), &podcast.artwork, px(72.), cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(podcast.title.clone()),
                            )
                            .when(podcast.explicit, |row| {
                                row.child(
                                    div()
                                        .px_1()
                                        .rounded(px(3.))
                                        .bg(theme.muted)
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("E"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(meta.join("  ·  ")),
                    )
                    .when(!description.is_empty(), |col| {
                        col.child(
                            div()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .line_clamp(2)
                                .child(description),
                        )
                    }),
            )
            .child(action)
            .into_any_element()
    }

    fn channel_row(
        &self,
        index: usize,
        channel: &YouTubeChannel,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let followed = self.subscribed.contains_key(&channel.channel_id)
            || self
                .subscribed
                .values()
                .any(|p| p.is_youtube && p.feedurl.contains(&channel.channel_id));
        let adding = self.adding.contains(&channel.channel_id);
        let recent: Vec<String> = channel
            .recent_videos
            .iter()
            .take(3)
            .map(|v| v.title.clone())
            .collect();
        let target = channel.clone();
        let action = if followed {
            Button::new(("channel-added", index))
                .icon(Fill(Ph::CheckCircle))
                .label(t(cx, "search.subscribed"))
                .outline()
                .disabled(true)
        } else {
            Button::new(("channel-add", index))
                .icon(Ph::Plus)
                .label(t(cx, "search.subscribe"))
                .primary()
                .loading(adding)
                .disabled(adding)
                .on_click(cx.listener(move |page, _, window, cx| {
                    page.subscribe_channel(target.clone(), window, cx)
                }))
        };
        h_flex()
            .id(("channel", index))
            .w_full()
            .gap_4()
            .p_3()
            .rounded(theme.radius_lg)
            .hover(|row| row.bg(theme.list_hover))
            .child(
                div()
                    .size(px(72.))
                    .flex_shrink_0()
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(theme.muted)
                    .child(
                        Icon::new(Ph::Broadcast)
                            .size(px(28.))
                            .text_color(theme.muted_foreground),
                    ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(channel.name.clone()),
                    )
                    .when(!channel.description.is_empty(), |col| {
                        col.child(
                            div()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .line_clamp(2)
                                .child(channel.description.clone()),
                        )
                    })
                    .when(!recent.is_empty(), |col| {
                        col.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .truncate()
                                .child(recent.join("  ·  ")),
                        )
                    }),
            )
            .child(action)
            .into_any_element()
    }

    fn body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some((_, results)) = self.results.get(&self.scope) else {
            let (title, body) = match self.scope {
                Scope::Library => ("search.library_hint_title", "search.library_hint_body"),
                _ => ("search.directory_hint_title", "search.directory_hint_body"),
            };
            return empty(Ph::MagnifyingGlass, t(cx, title), t(cx, body), cx);
        };
        match results {
            Loadable::Loading => crate::ui::skeleton::episode_rows(6, cx),
            Loadable::Failed(message) => failed(message, cx),
            Loadable::Ready(results) if results.is_empty() => empty(
                Ph::MagnifyingGlass,
                t(cx, "search.no_results_title"),
                t(cx, "search.no_results_body"),
                cx,
            ),
            Loadable::Ready(Results::Episodes(episodes)) => {
                let page = cx.entity().downgrade();
                let on_changed: episode_row::OnChanged = Rc::new(move |id, change, _, cx| {
                    page.update(cx, |page, cx| {
                        if let Some((_, Loadable::Ready(Results::Episodes(list)))) =
                            page.results.get_mut(&Scope::Library)
                            && let Some(e) = list.iter_mut().find(|e| e.episode_id == id)
                        {
                            episode_row::apply_change(e, change);
                            cx.notify();
                        }
                    })
                    .ok();
                });
                div()
                    .id("search-episodes")
                    .size_full()
                    .overflow_y_scroll()
                    .pb_8()
                    .child(
                        v_flex().gap_1().children(
                            episodes
                                .iter()
                                .map(|e| EpisodeRow::new(e.clone()).on_changed(on_changed.clone())),
                        ),
                    )
                    .into_any_element()
            }
            Loadable::Ready(Results::Podcasts(podcasts)) => {
                let podcasts = podcasts.clone();
                div()
                    .id("search-podcasts")
                    .size_full()
                    .overflow_y_scroll()
                    .pb_8()
                    .child(
                        v_flex().gap_1().children(
                            podcasts
                                .iter()
                                .enumerate()
                                .map(|(i, p)| self.podcast_row(i, p, cx)),
                        ),
                    )
                    .into_any_element()
            }
            Loadable::Ready(Results::Channels(channels)) => {
                let channels = channels.clone();
                div()
                    .id("search-channels")
                    .size_full()
                    .overflow_y_scroll()
                    .pb_8()
                    .child(
                        v_flex().gap_1().children(
                            channels
                                .iter()
                                .enumerate()
                                .map(|(i, c)| self.channel_row(i, c, cx)),
                        ),
                    )
                    .into_any_element()
            }
        }
    }
}

/// Feed URLs compared loosely: scheme, `www.` and a trailing slash don't matter.
fn feed_key(url: &str) -> String {
    let url = url.trim().to_lowercase();
    let url = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(&url);
    let url = url.strip_prefix("www.").unwrap_or(url);
    url.trim_end_matches('/').to_string()
}

impl Render for SearchPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = SCOPES.iter().position(|s| *s == self.scope).unwrap_or(0);
        let searching = self.query(cx);
        let header = page_header(t(cx, "nav.search"), cx);
        let bar = v_flex()
            .gap_3()
            .pb_4()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div().flex_1().max_w(px(720.)).child(
                            Input::new(&self.input)
                                .large()
                                .cleanable(true)
                                .prefix(Icon::new(Ph::MagnifyingGlass)),
                        ),
                    )
                    .child(
                        Button::new("go")
                            .label(t(cx, "search.search"))
                            .primary()
                            .large()
                            .disabled(searching.is_empty())
                            .on_click(
                                cx.listener(|page, _, _, cx| page.search(page.scope, true, cx)),
                            ),
                    ),
            )
            .child(h_flex().child(segmented(
                "scopes",
                SCOPES.iter().map(|s| t(cx, s.label())).collect(),
                selected,
                cx.listener(|page, index: &usize, _, cx| page.select(*index, cx)),
                cx,
            )));
        let body = self.body(cx);
        v_flex()
            .size_full()
            .px_8()
            .pt_6()
            .child(header)
            .child(bar)
            .child(div().flex_1().min_h_0().child(body))
    }
}

#[cfg(test)]
mod tests {
    use super::feed_key;

    #[test]
    fn feed_keys_ignore_scheme_and_slash() {
        assert_eq!(
            feed_key("https://www.Example.com/feed/"),
            "example.com/feed"
        );
        assert_eq!(feed_key("http://example.com/feed"), "example.com/feed");
    }
}
