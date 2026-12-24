//! The full Now Playing view: big cover, transport, and the episode's chapters, notes and
//! transcript. It slides up over the window from the player bar.

use crate::ui::Labelled as _;
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, Size, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::{Chapter, EpisodeKey};

use crate::i18n::{t, tf};
use crate::icons::Ph;
use crate::runtime;
use crate::session::Session;
use crate::settings::Settings;
use crate::ui::actions::{self, CloseNowPlaying};
use crate::ui::controls::{self, SeekBar};
use crate::ui::cover::Cover;
use crate::ui::motion::PlayIcon;
use crate::ui::player::Player;
use crate::ui::shell::{self, Route};
use crate::ui::transcript::TranscriptView;
use crate::ui::{clock, segmented};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Chapters,
    Notes,
    Transcript,
}

pub struct NowPlaying {
    player: Entity<Player>,
    seek: Entity<SeekBar>,
    /// The episode the chapters are for.
    loaded_for: Option<EpisodeKey>,
    chapters: Vec<Chapter>,
    transcript: Entity<TranscriptView>,
    tab: Tab,
    _load: Option<Task<()>>,
    _observe: Subscription,
}

impl NowPlaying {
    pub fn new(player: Entity<Player>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _observe = cx.observe(&player, |view, _, cx| {
            view.load_chapters(cx);
            cx.notify();
        });
        let transcript = cx.new(|cx| TranscriptView::new(player.clone(), true, cx));
        cx.observe(&transcript, |_, _, cx| cx.notify()).detach();
        let seek = cx.new(|cx| SeekBar::new(player.clone(), window, cx));
        let mut view = Self {
            player,
            seek,
            loaded_for: None,
            chapters: Vec::new(),
            transcript,
            tab: if crate::ui::transcript::dev_tab_is_transcript() {
                Tab::Transcript
            } else {
                Tab::Chapters
            },
            _load: None,
            _observe,
        };
        view.load_chapters(cx);
        view
    }

    /// Fetches the chapters when the episode changes.
    fn load_chapters(&mut self, cx: &mut Context<Self>) {
        let Some(episode) = self.player.read(cx).state().current_episode.clone() else {
            return;
        };
        let key = episode.key();
        if self.loaded_for == Some(key) {
            return;
        }
        self.loaded_for = Some(key);
        self.chapters.clear();
        self.transcript
            .update(cx, |view, cx| view.set_episode(episode.clone(), cx));
        if key.is_youtube {
            return;
        }
        let api = cx.global::<Session>().api();
        let request = runtime::spawn(async move { api.get_podcasting2(key.episode_id).await });
        self._load = Some(cx.spawn(async move |this, cx| {
            if let Ok(Ok(extras)) = request.await {
                this.update(cx, |view, cx| {
                    view.chapters = extras.chapters.into_iter().filter(|c| c.toc).collect();
                    cx.notify();
                })
                .ok();
            }
        }));
    }

    fn chapter_list(&self, position: f64, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let accent = crate::theme::accent(cx);
        let current = self.chapters.iter().rposition(|c| c.start <= position);
        v_flex()
            .gap_0p5()
            .children(self.chapters.iter().enumerate().map(|(i, chapter)| {
                let active = current == Some(i);
                let start = Duration::from_secs_f64(chapter.start.max(0.0));
                h_flex()
                    .id(("np-chapter", i))
                    .gap_4()
                    .px_3()
                    .py_2()
                    .rounded(theme.radius)
                    .cursor_pointer()
                    .when(active, |row| row.bg(theme.list_active))
                    .hover(|row| row.bg(theme.list_hover))
                    .on_click(move |_, _, cx| {
                        if let Some(session) = cx.try_global::<Session>() {
                            let _ = session.playback().seek(start);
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
                            .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
                            .child(chapter.title.clone()),
                    )
                    .when(active, |row| {
                        row.child(Icon::new(Ph::SpeakerHigh).small().text_color(accent))
                    })
                    .when_some(web_link(chapter.url.as_deref()), |row, url| {
                        row.child(
                            Button::new(("np-chapter-link", i))
                                .icon(Ph::ArrowSquareOut)
                                .ghost()
                                .xsmall()
                                .labelled(t(cx, "episode.chapter_link"))
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    cx.open_url(&url)
                                }),
                        )
                    })
            }))
            .into_any_element()
    }
}

impl Render for NowPlaying {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A narrow window stacks the cover above the notes.
        let narrow = window.viewport_size().width < crate::ui::shell::NARROW_WINDOW;
        let art_size = if narrow { 280. } else { 360. };
        let player = self.player.read(cx);
        let state = player.state().clone();
        let playing = player.is_playing();
        let loading = player.is_loading();
        let Some(episode) = state.current_episode.clone() else {
            return div().into_any_element();
        };
        let art = episode.episode_artwork.clone();
        let wash = crate::art_colors::wash(&art, cx)
            .unwrap_or_else(|| crate::theme::accent(cx).opacity(0.22));
        let accent =
            crate::art_colors::accent(&art, cx).unwrap_or_else(|| crate::theme::accent(cx));
        let theme = cx.theme().clone();
        let settings = cx.global::<Settings>();
        let (back, forward) = (settings.skip_back_secs, settings.skip_forward_secs);
        let position = state.current_position.as_secs_f64();
        // A chapter can bring its own picture.
        let art_url = self
            .chapters
            .iter()
            .rfind(|c| c.start <= position)
            .and_then(|c| c.img.clone())
            .filter(|url| !url.is_empty())
            .unwrap_or_else(|| episode.episode_artwork.clone());

        let play = div()
            .id("np-play")
            .size(px(72.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.primary)
            .shadow_lg()
            .cursor_pointer()
            .hover(|b| b.bg(theme.primary_hover))
            .on_click(|_, _, cx| actions::toggle_play(cx))
            .map(|b| {
                if loading {
                    b.child(Spinner::new().large().color(theme.primary_foreground))
                } else {
                    b.child(PlayIcon::new(
                        "np-play-icon",
                        playing,
                        px(30.),
                        theme.primary_foreground,
                    ))
                }
            });

        let podcast_id = episode.podcast_id;
        let open_episode = episode.clone();
        let left = v_flex()
            .w(px(380.))
            .flex_shrink_0()
            .items_center()
            .gap_5()
            .child(
                // The cover sits back a little while paused.
                div()
                    .size(px(art_size))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .size_full()
                            .rounded(px(16.))
                            .shadow_2xl()
                            .child(Cover::new("np-art", &art_url, None, px(16.)))
                            .with_spring(
                                "np-art-scale",
                                SpringAnimation::new(SpringConfig::new(170., 22., 1.))
                                    .to(if playing { 1.0_f32 } else { 0.9 }),
                                move |art, scale: f32| art.size(px(art_size * scale)),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .w_full()
                    .items_center()
                    .gap_1()
                    .when_some(episode.podcast_name.clone(), |col, name| {
                        col.child(
                            div()
                                .id("np-podcast")
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(accent)
                                .truncate()
                                .when_some(podcast_id, |d, id| {
                                    d.cursor_pointer().hover(|d| d.underline()).on_click(
                                        move |_, window, cx| {
                                            window.dispatch_action(Box::new(CloseNowPlaying), cx);
                                            shell::go_to_podcast(id, window, cx);
                                        },
                                    )
                                })
                                .child(name),
                        )
                    })
                    .child(
                        div()
                            .id("np-title")
                            .w_full()
                            .text_xl()
                            .font_weight(FontWeight::BOLD)
                            .text_center()
                            // Two lines; `line_clamp` misplaces centred text.
                            .max_h(px(64.))
                            .overflow_hidden()
                            .cursor_pointer()
                            .hover(|d| d.underline())
                            .on_click(move |_, window, cx| {
                                window.dispatch_action(Box::new(CloseNowPlaying), cx);
                                shell::go(
                                    Route::Episode(Box::new(open_episode.clone())),
                                    window,
                                    cx,
                                );
                            })
                            .child(episode.episode_title.clone()),
                    ),
            )
            .child(self.seek.clone())
            .child(
                h_flex()
                    .gap_6()
                    .items_center()
                    .child(
                        Button::new("np-back")
                            .icon(Icon::new(Ph::ArrowCounterClockwise).size(px(26.)))
                            .ghost()
                            .large()
                            .rounded_full()
                            .disabled(state.live)
                            .labelled(tf(cx, "player.skip_back", &[("seconds", &back)]))
                            .on_click(|_, _, cx| actions::skip_back(cx)),
                    )
                    .child(play)
                    .child(
                        Button::new("np-forward")
                            .icon(Icon::new(Ph::ArrowClockwise).size(px(26.)))
                            .ghost()
                            .large()
                            .rounded_full()
                            .disabled(state.live)
                            .labelled(tf(cx, "player.skip_forward", &[("seconds", &forward)]))
                            .on_click(|_, _, cx| actions::skip_forward(cx)),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(controls::speed_button("np-speed", state.speed, cx))
                    .child(controls::sleep_button(
                        "np-sleep",
                        state.sleep,
                        state.live,
                        Size::Medium,
                        cx,
                    ))
                    .child(controls::flag_button("np-flag", Size::Medium, cx))
                    .children(crate::ui::devices::button("np-devices", Size::Medium, cx)),
            );

        let notes = episode.episode_description.trim().to_string();
        let has_chapters = !self.chapters.is_empty();
        let has_transcript = self.transcript.read(cx).has_content();
        let mut tabs: Vec<(Tab, &str)> = Vec::new();
        if has_chapters {
            tabs.push((Tab::Chapters, "episode.chapters"));
        }
        tabs.push((Tab::Notes, "episode.show_notes"));
        if has_transcript {
            tabs.push((Tab::Transcript, "transcript.title"));
        }
        let tab = if tabs.iter().any(|(t, _)| *t == self.tab) {
            self.tab
        } else {
            tabs[0].0
        };
        let selected = tabs.iter().position(|(t, _)| *t == tab).unwrap_or(0);
        let choices: Vec<Tab> = tabs.iter().map(|(t, _)| *t).collect();
        let detail = if tab == Tab::Transcript {
            div()
                .flex_1()
                .min_h_0()
                .child(self.transcript.clone())
                .into_any_element()
        } else {
            div()
                .id("np-detail")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .pr_2()
                .map(|d| match tab {
                    Tab::Chapters => d.child(self.chapter_list(position, cx)),
                    Tab::Notes if notes.is_empty() => d.child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(t(cx, "now_playing.no_notes")),
                    ),
                    _ => d.child(
                        TextView::html(("np-notes", episode.episode_id as u64), notes.clone())
                            .selectable(true)
                            .text_color(theme.foreground),
                    ),
                })
                .into_any_element()
        };
        let right = v_flex()
            .flex_1()
            .min_w_0()
            .map(|col| {
                if narrow {
                    col.w_full().h(px(480.))
                } else {
                    col.h_full()
                }
            })
            .gap_4()
            .child(if tabs.len() > 1 {
                h_flex()
                    .child(segmented(
                        "np-tabs",
                        tabs.iter().map(|(_, key)| t(cx, key)).collect(),
                        selected,
                        cx.listener(move |view, index: &usize, _, cx| {
                            view.tab = choices[*index];
                            cx.notify();
                        }),
                        cx,
                    ))
                    .into_any_element()
            } else {
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t(cx, "episode.show_notes"))
                    .into_any_element()
            })
            .child(detail);

        v_flex()
            .size_full()
            .bg(theme.background)
            .child(
                div()
                    .size_full()
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(wash, 0.),
                        linear_color_stop(wash.opacity(0.0), 0.75),
                    ))
                    .child(
                        v_flex()
                            .size_full()
                            .px_10()
                            .pt_4()
                            .pb_8()
                            .gap_4()
                            .child(
                                h_flex()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.muted_foreground)
                                            .child(t(cx, "now_playing.title").to_uppercase()),
                                    )
                                    .child(
                                        Button::new("np-close")
                                            .icon(Ph::CaretDown)
                                            .ghost()
                                            .labelled(t(cx, "now_playing.close"))
                                            .on_click(|_, window, cx| {
                                                window
                                                    .dispatch_action(Box::new(CloseNowPlaying), cx)
                                            }),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .id("np-body")
                                    .flex_1()
                                    .min_h_0()
                                    .items_start()
                                    .gap_12()
                                    .when(narrow, |body| {
                                        body.flex_col().items_center().gap_8().overflow_y_scroll()
                                    })
                                    .child(left)
                                    .child(right),
                            ),
                    ),
            )
            .into_any_element()
    }
}

/// A chapter's link, if it's one a browser should open.
fn web_link(url: Option<&str>) -> Option<String> {
    let url = url?.trim();
    (url.starts_with("https://") || url.starts_with("http://")).then(|| url.to_string())
}
