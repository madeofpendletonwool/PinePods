//! Adding from an address: one episode, a podcast's feed (private ones too), or a
//! YouTube channel.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::{ApiError, LinkResult, LinkedEpisode, Podcast};

use crate::i18n::t;
use crate::icons::Ph;
use crate::session::Session;
use crate::ui::request::{ask, notify_done, send};
use crate::ui::shell::{Route, go};

/// Opens the dialog; with an `address` it looks it up straight away.
pub fn open(address: Option<String>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| AddLink::new(address, window, cx));
    window.open_dialog(cx, move |dialog, _, cx| {
        dialog
            .title(t(cx, "add_link.title"))
            .w(px(560.))
            .child(view.clone())
    });
}

struct AddLink {
    address: Entity<InputState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    /// The sign-in fields for a private feed are showing.
    private: bool,
    found: Option<LinkResult>,
    /// The podcast found, when it's already in the library.
    followed: Option<Podcast>,
    busy: bool,
    problem: Option<SharedString>,
    _enter: Vec<Subscription>,
}

fn is_youtube(address: &str) -> bool {
    let rest = address.split_once("://").map_or(address, |(_, rest)| rest);
    let host = rest.split(['/', '?']).next().unwrap_or("");
    let host = host.strip_prefix("www.").unwrap_or(host);
    matches!(host, "youtube.com" | "m.youtube.com")
        && ["/@", "/channel/", "/c/", "/user/"]
            .iter()
            .any(|p| rest.contains(p))
}

impl AddLink {
    fn new(address: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let lookup = address.is_some();
        let address = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://")
                .default_value(address.unwrap_or_default())
        });
        let username =
            cx.new(|cx| InputState::new(window, cx).placeholder(t(cx, "add_link.username")));
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t(cx, "add_link.password"))
                .masked(true)
        });
        address.update(cx, |input, cx| input.focus(window, cx));
        let _enter = vec![
            cx.subscribe_in(&address, window, |view, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => view.find(window, cx),
                InputEvent::Change => {
                    view.found = None;
                    view.problem = None;
                    cx.notify();
                }
                _ => {}
            }),
            cx.subscribe_in(&password, window, |view, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    view.follow(None, window, cx)
                }
            }),
        ];
        if lookup {
            cx.defer_in(window, |view, window, cx| view.find(window, cx));
        }
        Self {
            address,
            username,
            password,
            private: false,
            found: None,
            followed: None,
            busy: false,
            problem: None,
            _enter,
        }
    }

    fn typed(&self, cx: &App) -> String {
        self.address.read(cx).value().trim().to_string()
    }

    fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let address = self.typed(cx);
        if address.is_empty() || self.busy {
            return;
        }
        if is_youtube(&address) {
            return self.follow_channel(address, window, cx);
        }
        self.busy = true;
        self.problem = None;
        self.found = None;
        self.followed = None;
        cx.notify();
        let api = cx.global::<Session>().api();
        send(
            window,
            cx,
            async move {
                let found = api.http().find_linked_episode(&address).await?;
                let feed = found.episodes.iter().find_map(|e| e.feed_url.clone());
                let followed = match feed {
                    Some(feed) => api
                        .get_podcasts()
                        .await?
                        .into_iter()
                        .find(|p| p.feedurl == feed),
                    None => None,
                };
                Ok::<_, ApiError>((found, followed))
            },
            |view: &mut Self, result, _, cx| {
                view.busy = false;
                let result = result.map(|(found, followed)| {
                    view.followed = followed;
                    found
                });
                match result {
                    Ok(found) if found.episodes.is_empty() => {
                        view.problem = Some(t(
                            cx,
                            match found.problem.as_deref() {
                                Some("invalid") => "add_link.invalid",
                                Some("blocked") => "add_link.blocked",
                                Some(_) => "add_link.unreachable",
                                None => "add_link.nothing",
                            },
                        ));
                    }
                    Ok(found) => view.found = Some(found),
                    Err(e) => view.problem = Some(e),
                }
            },
        );
    }

    fn follow_channel(&mut self, address: String, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        cx.notify();
        let api = cx.global::<Session>().api();
        send(
            window,
            cx,
            async move {
                let found = api.search_youtube(&address).await?;
                match found.first() {
                    Some(channel) => api
                        .subscribe_youtube(&channel.channel_id)
                        .await
                        .map(|_| true),
                    None => Ok(false),
                }
            },
            |view: &mut Self, result, window, cx| {
                view.busy = false;
                match result {
                    Ok(true) => {
                        window.close_dialog(cx);
                        notify_done("search.channel_added", window, cx);
                    }
                    Ok(false) => view.problem = Some(t(cx, "add_link.nothing")),
                    Err(e) => view.problem = Some(e),
                }
            },
        );
    }

    /// Follows a podcast by its feed: the one found, or what was typed.
    fn follow(&mut self, feed: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let feed = feed.unwrap_or_else(|| self.typed(cx));
        if feed.is_empty() || self.busy {
            return;
        }
        let username = self.username.read(cx).value().trim().to_string();
        let password = self.password.read(cx).value().to_string();
        self.busy = true;
        self.problem = None;
        cx.notify();
        let api = cx.global::<Session>().api();
        send(
            window,
            cx,
            async move {
                let sign_in =
                    (!username.is_empty()).then_some((username.as_str(), password.as_str()));
                api.http().add_feed(&feed, sign_in).await?;
                let podcasts = api.get_podcasts().await?;
                Ok::<_, ApiError>(podcasts.into_iter().find(|p| p.feedurl == feed))
            },
            |view: &mut Self, result, window, cx| {
                view.busy = false;
                match result {
                    Ok(podcast) => {
                        window.close_dialog(cx);
                        notify_done("add_link.followed", window, cx);
                        let route = match podcast {
                            Some(podcast) => Route::Podcast(Box::new(podcast)),
                            None => Route::Podcasts,
                        };
                        go(route, window, cx);
                    }
                    Err(e) => view.problem = Some(e),
                }
            },
        );
    }

    /// Keeps an episode in the library and opens it.
    fn keep(&mut self, episode: LinkedEpisode, window: &mut Window, cx: &mut Context<Self>) {
        let api = cx.global::<Session>().api();
        window.close_dialog(cx);
        ask(
            window,
            cx,
            async move {
                let key = api.http().keep_linked_episode(&episode).await?;
                api.get_episode_metadata(key).await
            },
            |episode, window, cx| go(Route::Episode(Box::new(episode)), window, cx),
        );
    }

    fn results(&self, found: &LinkResult, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let feed = found.episodes.iter().find_map(|e| e.feed_url.clone());
        let podcast = found.episodes.iter().find_map(|e| e.podcast_title.clone());
        v_flex()
            .gap_2()
            .when_some(feed, |col, feed| {
                col.child(
                    h_flex()
                        .gap_3()
                        .px_3()
                        .py_2()
                        .rounded(theme.radius)
                        .bg(theme.muted)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .child(podcast.unwrap_or_else(|| feed.clone())),
                        )
                        .child(if let Some(podcast) = self.followed.clone() {
                            Button::new("open-found")
                                .icon(Ph::CheckCircle)
                                .label(t(cx, "add_link.following"))
                                .small()
                                .outline()
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    go(Route::Podcast(Box::new(podcast.clone())), window, cx);
                                })
                        } else {
                            Button::new("follow-found")
                                .label(t(cx, "add_link.follow"))
                                .small()
                                .primary()
                                .disabled(self.busy)
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    view.follow(Some(feed.clone()), window, cx)
                                }))
                        }),
                )
            })
            .child(
                v_flex()
                    .id("found-episodes")
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .gap_1()
                    .children(found.episodes.iter().enumerate().map(|(i, episode)| {
                        let target = episode.clone();
                        let mut detail: Vec<String> = Vec::new();
                        detail.extend(episode.pub_date.as_deref().map(crate::ui::date));
                        detail.extend(
                            episode
                                .duration
                                .filter(|d| *d > 0)
                                .map(|d| crate::ui::clock(d.max(0) as u64)),
                        );
                        h_flex()
                            .gap_3()
                            .py_1()
                            .child(crate::ui::cover(
                                ("found-art", i),
                                episode.artwork_url.as_deref().unwrap_or_default(),
                                px(44.),
                                cx,
                            ))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().child(episode.title.clone()))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(detail.join(" · ")),
                                    ),
                            )
                            .child(
                                Button::new(("keep-found", i))
                                    .label(t(cx, "add_link.add"))
                                    .small()
                                    .outline()
                                    .on_click(cx.listener(move |view, _, window, cx| {
                                        view.keep(target.clone(), window, cx)
                                    })),
                            )
                    })),
            )
    }
}

impl Render for AddLink {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let results = self.found.clone().map(|found| self.results(&found, cx));
        v_flex()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(t(cx, "add_link.body")),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.address)))
                    .child(
                        Button::new("find-link")
                            .label(t(cx, "add_link.find"))
                            .primary()
                            .loading(self.busy)
                            .on_click(cx.listener(|view, _, window, cx| view.find(window, cx))),
                    ),
            )
            .when_some(self.problem.clone(), |col, problem| {
                col.child(div().text_sm().text_color(theme.danger).child(problem))
            })
            .children(results)
            .child(
                h_flex().child(
                    Button::new("private-feed")
                        .label(t(cx, "add_link.private"))
                        .icon(if self.private {
                            Ph::CaretUp
                        } else {
                            Ph::CaretDown
                        })
                        .ghost()
                        .small()
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.private = !view.private;
                            cx.notify();
                        })),
                ),
            )
            .when(self.private, |col| {
                col.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(t(cx, "add_link.private_body")),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(div().flex_1().child(Input::new(&self.username)))
                        .child(
                            div()
                                .flex_1()
                                .child(Input::new(&self.password).mask_toggle()),
                        )
                        .child(
                            Button::new("follow-private")
                                .label(t(cx, "add_link.follow"))
                                .outline()
                                .disabled(self.busy)
                                .on_click(
                                    cx.listener(|view, _, window, cx| {
                                        view.follow(None, window, cx)
                                    }),
                                ),
                        ),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::is_youtube;

    #[test]
    fn knows_a_youtube_channel() {
        for yes in [
            "https://www.youtube.com/@name",
            "youtube.com/channel/UC1",
            "https://m.youtube.com/c/name",
        ] {
            assert!(is_youtube(yes), "{yes}");
        }
        for no in [
            "https://www.youtube.com/watch?v=1",
            "https://example.com/?u=youtube.com/@a",
            "https://notyoutube.com/@a",
        ] {
            assert!(!is_youtube(no), "{no}");
        }
    }
}
