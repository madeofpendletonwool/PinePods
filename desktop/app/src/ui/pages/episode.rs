//! One episode: cover, title, actions, chapters, the show notes and the transcript.

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::{Chapter, CreditedPerson, Episode};

use crate::i18n::t;
use crate::icons::{Fill, Ph};
use crate::runtime;
use crate::session::Session;
use crate::ui::Labelled as _;
use crate::ui::actions::{self, Change};
use crate::ui::notes::NotesSection;
use crate::ui::player::Player;
use crate::ui::shell;
use crate::ui::transcript::{TranscriptView, dev_tab_is_transcript};
use crate::ui::{clock, cover, episode_edit, episode_row, segmented};

pub struct EpisodePage {
    episode: Episode,
    chapters: Vec<Chapter>,
    /// The full episode (with its show notes) is still on its way.
    loading: bool,
    people: Vec<CreditedPerson>,
    player: Entity<Player>,
    transcript: Entity<TranscriptView>,
    my_notes: Entity<NotesSection>,
    showing_transcript: bool,
    _tasks: Vec<Task<()>>,
    _observe: Subscription,
    _observe_transcript: Subscription,
}

impl EpisodePage {
    pub fn new(episode: Episode, player: Entity<Player>, cx: &mut Context<Self>) -> Self {
        let _observe = cx.observe(&player, |_, _, cx| cx.notify());
        let api = cx.global::<Session>().api();
        let key = episode.key();
        // List rows can be missing the show notes or flags; the metadata call has all.
        let metadata = {
            let api = api.clone();
            runtime::spawn(async move { api.get_episode_metadata(key).await })
        };
        let extras = runtime::spawn(async move {
            if key.is_youtube {
                return Ok(Default::default());
            }
            api.get_podcasting2(key.episode_id).await
        });
        let load_metadata = cx.spawn(async move |this, cx| {
            let result = metadata.await;
            this.update(cx, |page, cx| {
                page.loading = false;
                cx.notify();
            })
            .ok();
            if let Ok(Ok(full)) = result {
                this.update(cx, |page, cx| {
                    let artwork = std::mem::take(&mut page.episode.episode_artwork);
                    let podcast_name = page.episode.podcast_name.take();
                    page.episode = full;
                    if page.episode.episode_artwork.is_empty() {
                        page.episode.episode_artwork = artwork;
                    }
                    if page.episode.podcast_name.is_none() {
                        page.episode.podcast_name = podcast_name;
                    }
                    cx.notify();
                })
                .ok();
            }
        });
        let people = {
            let api = cx.global::<Session>().api();
            runtime::spawn(async move {
                if key.is_youtube {
                    return Ok(Vec::new());
                }
                api.get_episode_people(key.episode_id).await
            })
        };
        let load_people = cx.spawn(async move |this, cx| {
            if let Ok(Ok(people)) = people.await {
                this.update(cx, |page, cx| {
                    page.people = people;
                    cx.notify();
                })
                .ok();
            }
        });
        let load_extras = cx.spawn(async move |this, cx| {
            if let Ok(Ok(extras)) = extras.await {
                this.update(cx, |page, cx| {
                    page.chapters = extras.chapters.into_iter().filter(|c| c.toc).collect();
                    cx.notify();
                })
                .ok();
            }
        });
        let transcript = cx.new(|cx| {
            let mut view = TranscriptView::new(player.clone(), false, cx);
            view.set_episode(episode.clone(), cx);
            view
        });
        let _observe_transcript = cx.observe(&transcript, |_, _, cx| cx.notify());
        let my_notes = cx.new(|cx| NotesSection::episode(episode.key(), cx));
        Self {
            my_notes,
            episode,
            chapters: Vec::new(),
            loading: true,
            people: Vec::new(),
            player,
            transcript,
            showing_transcript: dev_tab_is_transcript(),
            _tasks: vec![load_metadata, load_extras, load_people],
            _observe,
            _observe_transcript,
        }
    }

    /// Show notes, or the transcript when there is one, under a switch.
    fn notes_and_transcript(&self, notes: String, cx: &mut Context<Self>) -> Option<AnyElement> {
        let has_transcript = self.transcript.read(cx).has_content();
        if notes.is_empty() && !has_transcript {
            return None;
        }
        let showing_transcript = has_transcript && (self.showing_transcript || notes.is_empty());
        let title = if has_transcript {
            h_flex()
                .pt_8()
                .pb_3()
                .child(segmented(
                    "episode-tabs",
                    vec![t(cx, "episode.show_notes"), t(cx, "transcript.title")],
                    showing_transcript as usize,
                    cx.listener(|page, index: &usize, _, cx| {
                        page.showing_transcript = *index == 1;
                        cx.notify();
                    }),
                    cx,
                ))
                .into_any_element()
        } else {
            section_title(t(cx, "episode.show_notes"), cx).into_any_element()
        };
        let body = if showing_transcript {
            // The transcript scrolls on its own, so its lines can be virtualized.
            div()
                .h(px(520.))
                .child(self.transcript.clone())
                .into_any_element()
        } else {
            TextView::html(
                ("notes", crate::ui::episode_ui_id(self.episode.key())),
                notes,
            )
            .selectable(true)
            .text_color(cx.theme().foreground)
            .into_any_element()
        };
        Some(
            v_flex()
                .max_w(px(760.))
                .child(title)
                .child(body)
                .into_any_element(),
        )
    }

    fn changed(&mut self, change: Change, cx: &mut Context<Self>) {
        episode_row::apply_change(&mut self.episode, change);
        cx.notify();
    }

    fn action_button(
        &self,
        id: &'static str,
        icon: impl Into<Icon>,
        label: &str,
        change: Change,
        cx: &mut Context<Self>,
    ) -> Button {
        let key = self.episode.key();
        let page = cx.entity().downgrade();
        Button::new(id)
            .icon(icon)
            .label(t(cx, label))
            .outline()
            .on_click(move |_, window, cx| {
                let page = page.clone();
                actions::apply(change, key, window, cx, move |ok, _, cx| {
                    if ok {
                        page.update(cx, |page, cx| page.changed(change, cx)).ok();
                    }
                });
            })
    }

    fn collections_button(&self, cx: &mut Context<Self>) -> Button {
        let key = self.episode.key();
        let page = cx.entity().downgrade();
        Button::new("collections")
            .icon(Ph::FolderSimplePlus)
            .label(t(cx, "collections.add"))
            .outline()
            .on_click(move |_, window, cx| {
                let page = page.clone();
                let on_saved: crate::ui::collections::OnSaved = Rc::new(move |saved, _, cx| {
                    let change = if saved { Change::Save } else { Change::Unsave };
                    page.update(cx, |page, cx| page.changed(change, cx)).ok();
                });
                crate::ui::collections::pick(key, Some(on_saved), window, cx)
            })
    }

    fn chapters(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let player = self.player.read(cx);
        let is_current = player.current() == Some(self.episode.key());
        let position = player.state().current_position.as_secs_f64();
        let playing_index = is_current
            .then(|| self.chapters.iter().rposition(|c| c.start <= position))
            .flatten();
        let accent = crate::theme::accent(cx);
        let theme = cx.theme();
        v_flex()
            .gap_1()
            .child(section_title(t(cx, "episode.chapters"), cx))
            .children(self.chapters.iter().enumerate().map(|(i, chapter)| {
                let active = playing_index == Some(i);
                let start = pinepods_core::seconds(chapter.start);
                let episode = self.episode.clone();
                h_flex()
                    .id(("chapter", i))
                    .gap_4()
                    .px_3()
                    .py_2()
                    .rounded(theme.radius)
                    .cursor_pointer()
                    .when(active, |row| row.bg(theme.list_active))
                    .hover(|row| row.bg(theme.list_hover))
                    .on_click(move |_, _, cx| {
                        let Some(session) = cx.try_global::<Session>() else {
                            return;
                        };
                        if is_current {
                            let _ = session.playback().seek(start);
                        } else {
                            let _ = session.playback().play_episode_from(episode.clone(), start);
                        }
                    })
                    .child(
                        div()
                            .w(px(64.))
                            .text_sm()
                            .text_color(if active {
                                accent
                            } else {
                                theme.muted_foreground
                            })
                            .child(clock(start.as_secs())),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
                            .child(chapter.title.clone()),
                    )
            }))
    }
}

fn section_title(title: SharedString, cx: &App) -> Div {
    crate::ui::section_title(title, cx).pt_8().pb_3()
}

impl Render for EpisodePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let episode = self.episode.clone();
        let player = self.player.read(cx);
        let current = player.current() == Some(episode.key());
        let playing = current && player.is_playing();
        let art = episode.episode_artwork.clone();
        let wash = crate::art_colors::wash(&art, cx);
        let accent =
            crate::art_colors::accent(&art, cx).unwrap_or_else(|| crate::theme::accent(cx));
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;

        let mut meta: Vec<SharedString> = Vec::new();
        if !episode.episode_pub_date.is_empty() {
            meta.push(crate::ui::date(&episode.episode_pub_date).into());
        }
        if let Some(length) = crate::ui::length(episode.episode_duration, cx) {
            meta.push(length);
        }
        let listened = episode.listen_duration.unwrap_or(0).max(0);
        let progress = (!episode.completed && listened > 0 && episode.episode_duration > 0)
            .then(|| (listened as f32 / episode.episode_duration as f32).clamp(0.0, 1.0));

        let play_episode = episode.clone();
        let play = Button::new("play")
            .icon(if playing {
                Fill(Ph::Pause)
            } else {
                Fill(Ph::Play)
            })
            .label(t(
                cx,
                if playing {
                    "player.pause"
                } else if progress.is_some() {
                    "episode.resume"
                } else {
                    "player.play"
                },
            ))
            .primary()
            .rounded_full()
            .on_click(move |_, _, cx| {
                if current {
                    actions::toggle_play(cx);
                } else {
                    actions::play(play_episode.clone(), cx);
                }
            });

        let buttons = h_flex()
            .flex_wrap()
            .gap_2()
            .pt_4()
            .child(play)
            .child(if episode.queued {
                self.action_button(
                    "queue",
                    Fill(Ph::Queue),
                    "episode.remove_from_queue",
                    Change::Unqueue,
                    cx,
                )
            } else {
                self.action_button(
                    "queue",
                    Ph::Queue,
                    "episode.add_to_queue",
                    Change::Queue,
                    cx,
                )
            })
            .child(if episode.saved {
                self.action_button(
                    "save",
                    Fill(Ph::BookmarkSimple),
                    "episode.unsave",
                    Change::Unsave,
                    cx,
                )
            } else {
                self.action_button("save", Ph::BookmarkSimple, "episode.save", Change::Save, cx)
            })
            .child(crate::downloads::episode_button(&episode, cx))
            .child(self.collections_button(cx))
            .when(!episode_edit::is_local(&episode), |row| {
                row.child(if episode.downloaded {
                    self.action_button(
                        "download",
                        Ph::Trash,
                        "episode.delete_from_server",
                        Change::DeleteDownload,
                        cx,
                    )
                } else {
                    self.action_button(
                        "download",
                        Ph::CloudArrowDown,
                        "episode.download_to_server",
                        Change::Download,
                        cx,
                    )
                })
            })
            .child(if episode.completed {
                self.action_button(
                    "played",
                    Ph::ArrowCounterClockwise,
                    "episode.mark_unplayed",
                    Change::MarkUnplayed,
                    cx,
                )
            } else {
                self.action_button(
                    "played",
                    Ph::CheckCircle,
                    "episode.mark_played",
                    Change::MarkPlayed,
                    cx,
                )
            })
            .when(episode_edit::has_items(&episode, cx), |row| {
                let episode = episode.clone();
                row.child(
                    Button::new("episode-more")
                        .icon(Ph::DotsThree)
                        .outline()
                        .labelled(t(cx, "episode.more_actions"))
                        .dropdown_menu(move |menu, _, cx| {
                            episode_edit::menu_items(menu, &episode, cx)
                        }),
                )
            });

        let podcast_id = episode.podcast_id;
        let hero = h_flex()
            .w_full()
            .items_start()
            .gap_6()
            .child(cover(
                ("episode-hero", crate::ui::episode_ui_id(episode.key())),
                &episode.episode_artwork,
                px(200.),
                cx,
            ))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .when_some(episode.podcast_name.clone(), |col, name| {
                        col.child(
                            div()
                                .id("podcast-link")
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(accent)
                                .when_some(podcast_id, |link, id| {
                                    link.cursor_pointer().hover(|l| l.underline()).on_click(
                                        move |_, window, cx| shell::go_to_podcast(id, window, cx),
                                    )
                                })
                                .child(name),
                        )
                    })
                    .child(
                        div()
                            .text_3xl()
                            .font_weight(FontWeight::BOLD)
                            .line_clamp(3)
                            .child(episode.episode_title.clone()),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .text_sm()
                            .text_color(muted)
                            .child(meta.join("  ·  "))
                            .when(episode.completed, |row| {
                                row.child(
                                    Icon::new(Fill(Ph::CheckCircle)).small().text_color(accent),
                                )
                                .child(t(cx, "episode.played"))
                            }),
                    )
                    .when_some(progress, |col, fraction| {
                        col.child(
                            h_flex()
                                .gap_3()
                                .pt_2()
                                .child(
                                    div()
                                        .h(px(4.))
                                        .w(px(220.))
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
                                .when_some(
                                    crate::ui::length(episode.episode_duration - listened, cx),
                                    |row, left| {
                                        row.child(div().text_xs().text_color(muted).child(
                                            crate::i18n::tf(
                                                cx,
                                                "home.time_left",
                                                &[("time", &left)],
                                            ),
                                        ))
                                    },
                                ),
                        )
                    })
                    .child(buttons),
            );

        let notes = episode.episode_description.trim().to_string();
        div()
            .id("episode-page")
            .size_full()
            .overflow_y_scroll()
            .px_8()
            .pt_6()
            .pb_8()
            .child(crate::ui::hero_backdrop(wash, &theme).child(div().max_w(px(960.)).child(hero)))
            .children(
                crate::ui::people::people_row("episode-person", &self.people, 12, cx).map(|row| {
                    v_flex()
                        .max_w(px(960.))
                        .child(section_title(t(cx, "people.title"), cx))
                        .child(row)
                }),
            )
            .when(!self.chapters.is_empty(), |page| {
                page.child(div().max_w(px(960.)).child(self.chapters(cx)))
            })
            .when(notes.is_empty() && self.loading, |page| {
                page.child(
                    v_flex()
                        .max_w(px(760.))
                        .child(section_title(t(cx, "episode.show_notes"), cx))
                        .child(crate::ui::skeleton::paragraph(7)),
                )
            })
            .child(div().max_w(px(760.)).child(self.my_notes.clone()))
            .children(self.notes_and_transcript(notes, cx))
    }
}
