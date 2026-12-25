//! The full Now Playing view: big cover, transport, and the episode's chapters, notes and
//! transcript. It slides up over the window from the player bar.

use crate::ui::Labelled as _;
use std::time::{Duration, Instant};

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
use crate::ui::video::VideoPane;
use crate::ui::{clock, segmented};

/// How long a full-screen picture's controls stay after the pointer stops.
const CONTROLS_FOR: Duration = Duration::from_secs(3);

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
    video: Entity<VideoPane>,
    /// The picture was turned off for this episode, to listen only.
    picture_off: bool,
    /// The picture fills the screen.
    full: bool,
    /// When the pointer last moved over a full-screen picture; its controls follow it.
    pointer_moved: Instant,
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
        let video = cx.new(|cx| VideoPane::new(player.clone(), cx));
        cx.observe(&video, |_, _, cx| cx.notify()).detach();
        let mut view = Self {
            video,
            picture_off: false,
            full: false,
            pointer_moved: Instant::now(),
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
        self.picture_off = false;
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

    /// The view came up or went away; the picture only decodes while it's up.
    pub fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.video.update(cx, |video, cx| {
            video.set_watched(open && !self.picture_off, cx)
        });
        if !open {
            self.leave_full(window, cx);
        }
    }

    pub fn is_full(&self) -> bool {
        self.full
    }

    fn enter_full(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.full = true;
        self.pointer_moved = Instant::now();
        if !window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        cx.notify();
    }

    pub fn leave_full(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.full) {
            if window.is_fullscreen() {
                window.toggle_fullscreen();
            }
            cx.notify();
        }
    }

    fn toggle_picture(&mut self, cx: &mut Context<Self>) {
        self.picture_off = !self.picture_off;
        let on = !self.picture_off;
        self.video.update(cx, |video, cx| video.set_watched(on, cx));
        cx.notify();
    }

    /// The picture over the whole window, with controls while the pointer moves.
    fn full_picture(
        &self,
        playing: bool,
        title: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let showing = !playing || self.pointer_moved.elapsed() < CONTROLS_FOR;
        let state = self.player.read(cx).state();
        let (sleep, live, speed) = (state.sleep, state.live, state.speed);
        let settings = cx.global::<Settings>();
        let (back, forward) = (settings.skip_back_secs, settings.skip_forward_secs);
        div()
            .id("full-picture")
            .size_full()
            .relative()
            .bg(black())
            .text_color(white())
            .on_mouse_move(cx.listener(|view, _, _, cx| {
                view.pointer_moved = Instant::now();
                cx.notify();
            }))
            .on_click(cx.listener(|view, event: &ClickEvent, window, cx| {
                if event.click_count() == 2 {
                    view.leave_full(window, cx);
                } else {
                    actions::toggle_play(cx);
                }
            }))
            .child(self.video.clone())
            .when(showing, |d| {
                d.child(
                    v_flex()
                        .id("full-controls")
                        .occlude()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .px_8()
                        .pt_12()
                        .pb_6()
                        .gap_3()
                        .bg(linear_gradient(
                            0.,
                            linear_color_stop(black().opacity(0.85), 0.),
                            linear_color_stop(black().opacity(0.), 1.),
                        ))
                        .child(
                            div()
                                .text_lg()
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate()
                                .child(title),
                        )
                        .child(self.seek.clone())
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    Button::new("full-back")
                                        .icon(Ph::ArrowCounterClockwise)
                                        .ghost()
                                        .disabled(live)
                                        .labelled(tf(cx, "player.skip_back", &[("seconds", &back)]))
                                        .on_click(|_, _, cx| actions::skip_back(cx)),
                                )
                                .child(
                                    Button::new("full-play")
                                        .icon(if playing { Ph::Pause } else { Ph::Play })
                                        .ghost()
                                        .labelled(t(
                                            cx,
                                            if playing {
                                                "player.pause"
                                            } else {
                                                "player.play"
                                            },
                                        ))
                                        .on_click(|_, _, cx| actions::toggle_play(cx)),
                                )
                                .child(
                                    Button::new("full-forward")
                                        .icon(Ph::ArrowClockwise)
                                        .ghost()
                                        .disabled(live)
                                        .labelled(tf(
                                            cx,
                                            "player.skip_forward",
                                            &[("seconds", &forward)],
                                        ))
                                        .on_click(|_, _, cx| actions::skip_forward(cx)),
                                )
                                .child(div().flex_1())
                                .child(controls::speed_button("full-speed", speed, cx))
                                .child(controls::sleep_button(
                                    "full-sleep",
                                    sleep,
                                    live,
                                    Size::Medium,
                                    cx,
                                ))
                                .child(
                                    Button::new("full-leave")
                                        .icon(Ph::CornersIn)
                                        .ghost()
                                        .labelled(t(cx, "video.leave_full"))
                                        .on_click(cx.listener(|view, _, window, cx| {
                                            view.leave_full(window, cx)
                                        })),
                                ),
                        ),
                )
            })
            .into_any_element()
    }

    fn chapter_list(&self, position: f64, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let accent = crate::theme::accent(cx);
        let current = self.chapters.iter().rposition(|c| c.start <= position);
        v_flex()
            .gap_0p5()
            .children(self.chapters.iter().enumerate().map(|(i, chapter)| {
                let active = current == Some(i);
                let start = pinepods_core::seconds(chapter.start);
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
        // A short window gives up cover so the controls stay in view.
        let height = f32::from(window.viewport_size().height);
        let art_size = (height - 480.).clamp(160., if narrow { 280. } else { 360. });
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

        // The picture's size, when there's one to show.
        let shape = self.video.read(cx).shape().filter(|_| !self.picture_off);
        if self.full && shape.is_some() {
            return self.full_picture(playing, episode.episode_title.clone().into(), cx);
        }
        let has_picture = shape.is_some() || (self.picture_off && state.video.is_some());
        let picture_width = if narrow {
            px(480.)
        } else {
            (window.viewport_size().width * 0.5).min(px(760.))
        };

        let tallest = px((height - 480.).clamp(200., 520.));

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
            .w(if shape.is_some() {
                picture_width
            } else {
                px(380.)
            })
            .flex_shrink_0()
            .items_center()
            .gap_5()
            .child(if let Some(shape) = shape {
                div()
                    .id("np-video")
                    .w(picture_width.min(tallest * shape))
                    .h((picture_width / shape).min(tallest))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .shadow_2xl()
                    .on_click(cx.listener(|view, event: &ClickEvent, window, cx| {
                        if event.click_count() == 2 {
                            view.enter_full(window, cx);
                        }
                    }))
                    .child(self.video.clone())
                    .into_any_element()
            } else {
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
                    )
                    .into_any_element()
            })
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
                    .children(crate::ui::devices::button("np-devices", Size::Medium, cx))
                    .when(has_picture, |row| {
                        row.child(
                            Button::new("np-picture")
                                .icon(if self.picture_off {
                                    Ph::VideoCameraSlash
                                } else {
                                    Ph::VideoCamera
                                })
                                .ghost()
                                .labelled(t(
                                    cx,
                                    if self.picture_off {
                                        "video.picture_on"
                                    } else {
                                        "video.picture_off"
                                    },
                                ))
                                .on_click(cx.listener(|view, _, _, cx| view.toggle_picture(cx))),
                        )
                    })
                    .when(shape.is_some(), |row| {
                        row.child(
                            Button::new("np-full")
                                .icon(Ph::CornersOut)
                                .ghost()
                                .labelled(t(cx, "video.full"))
                                .on_click(
                                    cx.listener(|view, _, window, cx| view.enter_full(window, cx)),
                                ),
                        )
                    }),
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
                        TextView::html(
                            ("np-notes", crate::ui::episode_ui_id(episode.key())),
                            notes.clone(),
                        )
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
