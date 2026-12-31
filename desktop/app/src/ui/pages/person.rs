//! A person's page: who they are, the shows they're on, and their episodes in your
//! library.

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::{EpisodeKey, PersonPodcast, PersonProfile};

use crate::i18n::{t, tn};
use crate::icons::Ph;
use crate::runtime;
use crate::session::Session;
use crate::ui::episode_row::{self, EpisodeRow};
use crate::ui::people::{avatar, role_label};
use crate::ui::player::Player;
use crate::ui::request;
use crate::ui::shell;
use crate::ui::{Loadable, cover, empty, failed, loading};

pub struct PersonPage {
    profile: Loadable<PersonProfile>,
    /// `None` until it's known.
    followed: Option<bool>,
    player: Entity<Player>,
    scroll: UniformListScrollHandle,
    _task: Task<()>,
    _observe: Subscription,
}

impl PersonPage {
    pub fn new(person_id: i64, player: Entity<Player>, cx: &mut Context<Self>) -> Self {
        let _observe = cx.observe(&player, |_, _, cx| cx.notify());
        let api = cx.global::<Session>().api();
        let request = runtime::spawn(async move { api.get_person(person_id).await });
        let _task = cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |page, cx| {
                page.profile = match result {
                    Ok(Ok(profile)) => Loadable::Ready(profile),
                    Ok(Err(e)) => Loadable::Failed(e.to_string().into()),
                    Err(e) => Loadable::Failed(e.to_string().into()),
                };
                cx.notify();
            })
            .ok();
        });
        let http = request::http(cx);
        request::load(
            cx,
            async move { http.followed_people().await },
            move |page: &mut Self, result, _| {
                page.followed = result
                    .ok()
                    .map(|p| p.iter().any(|p| p.person_id == Some(person_id)));
            },
        )
        .detach();
        Self {
            profile: Loadable::Loading,
            followed: None,
            player,
            scroll: UniformListScrollHandle::new(),
            _task,
            _observe,
        }
    }

    fn follow(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Loadable::Ready(profile) = &self.profile else {
            return;
        };
        let id = profile.person.id;
        self.followed = Some(on);
        cx.notify();
        let http = request::http(cx);
        request::send(
            window,
            cx,
            async move { http.follow_person(id, on).await },
            move |page: &mut Self, result, window, cx| {
                if let Err(e) = result {
                    page.followed = Some(!on);
                    request::notify_error(e, window, cx);
                }
            },
        );
    }

    fn changed(
        &mut self,
        key: EpisodeKey,
        change: crate::ui::actions::Change,
        cx: &mut Context<Self>,
    ) {
        if let Loadable::Ready(profile) = &mut self.profile
            && let Some(episode) = profile.episodes.iter_mut().find(|e| e.key() == key)
        {
            episode_row::apply_change(episode, change);
            cx.notify();
        }
    }
}

fn show_chip(podcast: &PersonPodcast, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let roles: Vec<SharedString> = podcast.roles.iter().map(|r| role_label(r, cx)).collect();
    let id = podcast.podcastid;
    h_flex()
        .id(SharedString::from(format!("show-{}", podcast.podcastname)))
        .gap_2()
        .p_1()
        .pr_3()
        .rounded(theme.radius_lg)
        .bg(theme.secondary)
        .when_some(id, |chip, id| {
            chip.cursor_pointer()
                .hover(|chip| chip.bg(theme.secondary_hover))
                .on_click(move |_, window, cx| shell::go_to_podcast(id, window, cx))
        })
        .child(cover(
            SharedString::from(format!("show-art-{}", podcast.podcastname)),
            podcast.artworkurl.as_deref().unwrap_or_default(),
            px(36.),
            cx,
        ))
        .child(
            v_flex()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(podcast.podcastname.clone()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(roles.join(", ")),
                ),
        )
        .into_any_element()
}

impl Render for PersonPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let profile = match &self.profile {
            Loadable::Loading => return loading(cx),
            Loadable::Failed(message) => return failed(message, cx),
            Loadable::Ready(profile) => profile,
        };
        let person = &profile.person;
        let website = person.href.clone().filter(|h| !h.trim().is_empty());
        let header = h_flex()
            .w_full()
            .gap_5()
            .pb_4()
            .child(avatar("person-photo", person.img.as_deref(), px(96.), cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .text_3xl()
                            .font_weight(FontWeight::BOLD)
                            .truncate()
                            .child(person.name.clone()),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(tn(
                                cx,
                                "common.episode_count",
                                profile.episodes.len() as i64,
                            )),
                    )
                    .when_some(website, |col, url| {
                        col.child(
                            h_flex().pt_2().child(
                                Button::new("person-website")
                                    .icon(Ph::Globe)
                                    .label(t(cx, "podcast.website"))
                                    .outline()
                                    .small()
                                    .on_click(move |_, _, cx| cx.open_url(&url)),
                            ),
                        )
                    }),
            )
            .when_some(self.followed, |row, on| {
                let button = Button::new("follow-person")
                    .on_click(cx.listener(move |page, _, window, cx| page.follow(!on, window, cx)));
                row.child(if on {
                    button.label(t(cx, "people.unfollow")).outline()
                } else {
                    button.label(t(cx, "people.follow")).primary()
                })
            });
        let shows = (!profile.podcasts.is_empty()).then(|| {
            h_flex()
                .flex_wrap()
                .gap_2()
                .pb_4()
                .children(profile.podcasts.iter().map(|p| show_chip(p, cx)))
        });
        let body = if profile.episodes.is_empty() {
            empty(
                Ph::MicrophoneStage,
                t(cx, "people.no_episodes_title"),
                t(cx, "people.no_episodes_body"),
                cx,
            )
        } else {
            let page = cx.entity().downgrade();
            let on_changed: episode_row::OnChanged = Rc::new(move |key, change, _, cx| {
                page.update(cx, |page, cx| page.changed(key, change, cx))
                    .ok();
            });
            uniform_list(
                "person-episodes",
                profile.episodes.len(),
                cx.processor(move |page, range: std::ops::Range<usize>, _, cx| {
                    let Loadable::Ready(profile) = &page.profile else {
                        return Vec::new();
                    };
                    let player = page.player.read(cx);
                    let (current, playing) = (player.current(), player.is_playing());
                    range
                        .filter_map(|i| profile.episodes.get(i))
                        .map(|episode| {
                            EpisodeRow::new(episode.clone())
                                .current(current == Some(episode.key()), playing)
                                .on_changed(on_changed.clone())
                                .into_any_element()
                        })
                        .collect()
                }),
            )
            .track_scroll(&self.scroll)
            .size_full()
            .into_any_element()
        };
        v_flex()
            .size_full()
            .px_8()
            .pt_6()
            .child(header)
            .children(shows)
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }
}
