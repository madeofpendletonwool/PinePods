//! The mini player: a small window with what's playing and what comes next, above
//! other windows.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::{Episode, EpisodeKey};

use super::APP_ID;
use crate::i18n::{t, tf};
use crate::icons::Ph;
use crate::session::Session;
use crate::settings::Settings;
use crate::ui::controls::SeekBar;
use crate::ui::motion::PlayIcon;
use crate::ui::player::Player;
use crate::ui::request::load;
use crate::ui::{Labelled as _, actions, cover};

const SIZE: (f32, f32) = (400., 330.);
const MIN_SIZE: (f32, f32) = (320., 176.);
/// Queued episodes listed below the player.
const UP_NEXT: usize = 3;

struct MiniWindow(AnyWindowHandle);

impl Global for MiniWindow {}

fn current(cx: &App) -> Option<AnyWindowHandle> {
    let window = cx.try_global::<MiniWindow>()?.0;
    cx.windows().contains(&window).then_some(window)
}

pub fn close(cx: &mut App) {
    if let Some(window) = current(cx) {
        window
            .update(cx, |_, window, _| window.remove_window())
            .ok();
    }
}

/// Opens the mini player, or brings it forward. It needs someone signed in.
pub fn open(cx: &mut App) {
    if !cx.has_global::<Session>() {
        return super::show_window(cx);
    }
    if let Some(window) = current(cx) {
        window
            .update(cx, |_, window, _| window.activate_window())
            .ok();
        return;
    }
    let bounds = match cx.primary_display() {
        // Bottom right, clear of the dock or taskbar.
        Some(display) => {
            let screen = display.bounds();
            let size = size(px(SIZE.0), px(SIZE.1));
            Bounds::new(
                point(
                    screen.right() - size.width - px(24.),
                    screen.bottom() - size.height - px(96.),
                ),
                size,
            )
        }
        None => Bounds::centered(None, size(px(SIZE.0), px(SIZE.1)), cx),
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(MIN_SIZE.0), px(MIN_SIZE.1))),
        titlebar: Some(TitlebarOptions {
            title: Some(t(cx, "mini.title")),
            appears_transparent: true,
            traffic_light_position: Some(point(px(10.), px(10.))),
        }),
        // X11 leaves pop-ups unmanaged, so they can't be moved or closed there; the
        // window manager's "always on top" does it instead.
        kind: if cfg!(target_os = "linux") {
            WindowKind::Normal
        } else {
            WindowKind::PopUp
        },
        is_minimizable: false,
        app_id: Some(APP_ID.into()),
        ..Default::default()
    };
    match gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| MiniPlayer::new(window, cx))
    }) {
        Ok((window, _)) => cx.set_global(MiniWindow(window)),
        Err(e) => tracing::warn!("couldn't open the mini player: {e:#}"),
    }
}

struct MiniPlayer {
    player: Entity<Player>,
    seek: Entity<SeekBar>,
    next: Vec<Episode>,
    next_for: Option<EpisodeKey>,
    _next: Task<()>,
    _observe: Subscription,
}

impl MiniPlayer {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let player = cx.new(Player::new);
        let seek = cx.new(|cx| SeekBar::new(player.clone(), window, cx));
        let _observe = cx.observe(&player, |view, _, cx| {
            view.load_next(false, cx);
            cx.notify();
        });
        let mut view = Self {
            player,
            seek,
            next: Vec::new(),
            next_for: None,
            _next: Task::ready(()),
            _observe,
        };
        view.load_next(true, cx);
        view
    }

    /// The queue after the episode playing, looked up again when that changes.
    fn load_next(&mut self, force: bool, cx: &mut Context<Self>) {
        let Some(session) = cx.try_global::<Session>() else {
            return;
        };
        let playing = self.player.read(cx).state().current_episode.as_ref();
        let playing = playing.map(Episode::key);
        if playing == self.next_for && !force {
            return;
        }
        self.next_for = playing;
        let api = session.api();
        self._next = load(
            cx,
            async move { api.get_queue().await },
            move |view: &mut Self, queue, _| {
                view.next = queue
                    .unwrap_or_default()
                    .into_iter()
                    .map(|item| item.episode)
                    .filter(|e| Some(e.key()) != playing)
                    .take(UP_NEXT)
                    .collect();
            },
        );
    }

    fn next_row(&self, episode: &Episode, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let id = crate::ui::episode_ui_id(episode.key());
        let target = episode.clone();
        h_flex()
            .id(("mini-next", id))
            .gap_2()
            .px_2()
            .py_1()
            .rounded(theme.radius)
            .cursor_pointer()
            .hover(|row| row.bg(theme.list_hover))
            .tab_index(0)
            .role(Role::Button)
            .aria_label(tf(cx, "mini.play", &[("title", &episode.episode_title)]))
            .on_click(move |_, _, cx| actions::play(target.clone(), cx))
            .child(cover(
                ("mini-next-art", id),
                &episode.episode_artwork,
                px(28.),
                cx,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .truncate()
                    .child(episode.episode_title.clone()),
            )
    }
}

impl Render for MiniPlayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let player = self.player.read(cx);
        let state = player.state().clone();
        let (playing, loading) = (player.is_playing(), player.is_loading());
        let settings = cx.global::<Settings>();
        let (back, forward) = (settings.skip_back_secs, settings.skip_forward_secs);
        let root = v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(crate::theme::FONT_FAMILY)
            .child(gpui_kit::component::TitleBar::new());
        let Some(episode) = state.current_episode.clone() else {
            return root.child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(t(cx, "tray.nothing_playing")),
            );
        };
        let play = Button::new("mini-play")
            .size(px(38.))
            .rounded_full()
            .primary()
            .labelled(t(
                cx,
                if playing {
                    "player.pause"
                } else {
                    "player.play"
                },
            ))
            .map(|b| {
                if loading {
                    b.child(Spinner::new().color(theme.primary_foreground))
                } else {
                    b.child(PlayIcon::new(
                        "mini-play-icon",
                        playing,
                        px(17.),
                        theme.primary_foreground,
                    ))
                }
            })
            .on_click(|_, _, cx| actions::toggle_play(cx));
        let room = window.viewport_size().height > px(250.);
        root.child(
            h_flex()
                .px_4()
                .pt_3()
                .gap_3()
                .child(cover("mini-art", &episode.episode_artwork, px(64.), cx))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .line_clamp(2)
                                .child(episode.episode_title.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .truncate()
                                .child(episode.podcast_name.clone().unwrap_or_default()),
                        ),
                ),
        )
        .child(div().px_2().pt_2().child(self.seek.clone()))
        .child(
            h_flex()
                .py_2()
                .gap_3()
                .justify_center()
                .child(
                    Button::new("mini-back")
                        .icon(Ph::ArrowCounterClockwise)
                        .ghost()
                        .small()
                        .disabled(state.live)
                        .labelled(tf(cx, "player.skip_back", &[("seconds", &back)]))
                        .on_click(|_, _, cx| actions::skip_back(cx)),
                )
                .child(play)
                .child(
                    Button::new("mini-forward")
                        .icon(Ph::ArrowClockwise)
                        .ghost()
                        .small()
                        .disabled(state.live)
                        .labelled(tf(cx, "player.skip_forward", &[("seconds", &forward)]))
                        .on_click(|_, _, cx| actions::skip_forward(cx)),
                ),
        )
        .when(room && !self.next.is_empty(), |col| {
            col.child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .px_2()
                    .pt_1()
                    .border_t_1()
                    .border_color(theme.border)
                    .children(self.next.iter().map(|e| self.next_row(e, cx))),
            )
        })
    }
}
