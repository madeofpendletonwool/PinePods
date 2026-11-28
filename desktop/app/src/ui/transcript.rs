//! An episode's transcript: the one its feed links to, else the one the server made.
//! Timed lines light up as the episode plays and jump there when clicked. When the
//! server can transcribe and there's no transcript, it offers to make one.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::{Api, Episode, EpisodeKey};
use pinepods_core::transcript::{self, Cue, Transcript};

use crate::i18n::t;
use crate::icons::Ph;
use crate::runtime;
use crate::session::Session;
use crate::ui::clock;
use crate::ui::player::Player;

/// After scrolling by hand, how long before following the episode again.
const HANDS_OFF: Duration = Duration::from_secs(6);

enum State {
    Loading,
    Timed(Rc<Vec<Cue>>),
    Text(Rc<Vec<String>>),
    /// The server is making one.
    Generating,
    /// None to show; `can_transcribe` when the server could make one.
    Missing {
        can_transcribe: bool,
    },
    Failed(SharedString),
}

/// What [`load`] found.
enum Found {
    Transcript(Transcript),
    Generating,
    Missing { can_transcribe: bool },
}

pub struct TranscriptView {
    episode: Option<Episode>,
    state: State,
    player: Entity<Player>,
    list: ListState,
    /// Keep the playing line in view (in Now Playing).
    follow: bool,
    /// The line last scrolled to, so following only moves when the line changes.
    followed: Option<usize>,
    scrolled_by_hand: Rc<Cell<Option<Instant>>>,
    requesting: bool,
    _load: Option<Task<()>>,
    _observe: Subscription,
}

impl TranscriptView {
    pub fn new(player: Entity<Player>, follow: bool, cx: &mut Context<Self>) -> Self {
        let _observe = cx.observe(&player, |view, _, cx| {
            view.follow_along(cx);
            cx.notify();
        });
        let list = ListState::new(0, ListAlignment::Top, px(400.));
        let scrolled_by_hand = Rc::new(Cell::new(None));
        let marker = scrolled_by_hand.clone();
        list.set_scroll_handler(move |_, _, _| marker.set(Some(Instant::now())));
        Self {
            episode: None,
            state: State::Loading,
            player,
            list,
            follow,
            followed: None,
            scrolled_by_hand,
            requesting: false,
            _load: None,
            _observe,
        }
    }

    /// Shows `episode`'s transcript, fetching it unless it's already the one shown.
    pub fn set_episode(&mut self, episode: Episode, cx: &mut Context<Self>) {
        if self.episode.as_ref().map(Episode::key) == Some(episode.key()) {
            // Keep the fuller copy (an episode page fills in its details later).
            self.episode = Some(episode);
            return;
        }
        let key = episode.key();
        self.episode = Some(episode);
        self.reload(key, cx);
    }

    fn reload(&mut self, key: EpisodeKey, cx: &mut Context<Self>) {
        self.state = State::Loading;
        self.followed = None;
        self.list.reset(0);
        let api = cx.global::<Session>().api();
        let request = runtime::spawn(load(api, key));
        self._load = Some(cx.spawn(async move |this, cx| {
            let found = request
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            this.update(cx, |view, cx| {
                if view.episode.as_ref().map(Episode::key) != Some(key) {
                    return;
                }
                view.state = match found {
                    Ok(Found::Transcript(Transcript::Timed(cues))) => {
                        view.list.reset(cues.len());
                        State::Timed(Rc::new(cues))
                    }
                    Ok(Found::Transcript(Transcript::Text(paragraphs))) => {
                        view.list.reset(paragraphs.len());
                        State::Text(Rc::new(paragraphs))
                    }
                    Ok(Found::Generating) => State::Generating,
                    Ok(Found::Missing { can_transcribe }) => State::Missing { can_transcribe },
                    Err(e) => State::Failed(e.to_string().into()),
                };
                view.follow_along(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Whether there's anything to show: a transcript, one on its way, or the offer
    /// to make one.
    pub fn has_content(&self) -> bool {
        !matches!(
            self.state,
            State::Missing {
                can_transcribe: false
            } | State::Failed(_)
        )
    }

    /// The line playing now, when this episode is the one playing.
    fn current_line(&self, cx: &App) -> Option<usize> {
        // While loading, the list may still be sized for nothing.
        if self.list.item_count() == 0 {
            return None;
        }
        let State::Timed(cues) = &self.state else {
            return None;
        };
        let player = self.player.read(cx);
        let episode = self.episode.as_ref()?;
        if player.current_id() != Some(episode.episode_id) {
            return None;
        }
        transcript::current(cues, player.state().current_position.as_secs_f64())
    }

    fn follow_along(&mut self, cx: &App) {
        if !self.follow {
            return;
        }
        let Some(line) = self.current_line(cx) else {
            return;
        };
        if self.followed == Some(line) {
            return;
        }
        self.followed = Some(line);
        let by_hand = self
            .scrolled_by_hand
            .get()
            .is_some_and(|at| at.elapsed() < HANDS_OFF);
        if !by_hand {
            // A couple of lines of what came before stay in view.
            self.list.scroll_to(ListOffset {
                item_ix: line.saturating_sub(2),
                offset_in_item: px(0.),
            });
        }
    }

    fn transcribe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(episode) = self.episode.as_ref() else {
            return;
        };
        if self.requesting {
            return;
        }
        self.requesting = true;
        cx.notify();
        let api = cx.global::<Session>().api();
        let id = episode.episode_id;
        let request = runtime::spawn(async move { api.transcribe_episode(id, false).await });
        cx.spawn_in(window, async move |this, cx| {
            let result = request
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            this.update_in(cx, |view, window, cx| {
                view.requesting = false;
                match result {
                    Ok(()) => {
                        view.state = State::Generating;
                        window.push_notification(
                            Notification::success(t(cx, "transcript.started")),
                            cx,
                        );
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

    fn message(&self, icon: Ph, text: SharedString, cx: &Context<Self>) -> Div {
        v_flex()
            .py_8()
            .gap_3()
            .items_center()
            .text_center()
            .child(
                Icon::new(icon)
                    .size(px(28.))
                    .text_color(cx.theme().muted_foreground),
            )
            .child(
                div()
                    .max_w(px(360.))
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(text),
            )
    }
}

/// Finds the transcript: the feed's, then the server's own.
async fn load(api: Api, key: EpisodeKey) -> pinepods_core::api::ApiResult<Found> {
    if key.is_youtube {
        return Ok(Found::Missing {
            can_transcribe: false,
        });
    }
    let links = api
        .get_podcasting2(key.episode_id)
        .await
        .map(|p| p.transcripts)
        .unwrap_or_default();
    if let Some(link) = transcript::best_link(&links) {
        match api.fetch_transcript(&link.url).await {
            Ok(content) => {
                let parsed = transcript::parse(&content, &link.mime_type);
                if !parsed.is_empty() {
                    return Ok(Found::Transcript(parsed));
                }
            }
            Err(e) => tracing::warn!("couldn't fetch the feed's transcript: {e}"),
        }
    }
    if let Some(stored) = api.get_generated_transcript(key.episode_id).await? {
        if stored.is_in_progress() {
            return Ok(Found::Generating);
        }
        if stored.is_complete() {
            let cues = stored
                .segments
                .as_deref()
                .map(transcript::from_segments)
                .unwrap_or_default();
            if !cues.is_empty() {
                return Ok(Found::Transcript(Transcript::Timed(cues)));
            }
            if let Some(text) = stored.full_text.filter(|t| !t.trim().is_empty()) {
                return Ok(Found::Transcript(transcript::parse(&text, "text/plain")));
            }
        }
    }
    let can_transcribe = api
        .get_ai_status()
        .await
        .map(|s| s.available)
        .unwrap_or(false);
    Ok(Found::Missing { can_transcribe })
}

impl Render for TranscriptView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let accent = crate::theme::accent(cx);
        match &self.state {
            State::Loading => h_flex()
                .py_8()
                .justify_center()
                .child(Spinner::new().color(accent))
                .into_any_element(),
            State::Failed(message) => self
                .message(Ph::WarningCircle, message.clone(), cx)
                .into_any_element(),
            State::Generating => self
                .message(Ph::HourglassMedium, t(cx, "transcript.generating"), cx)
                .into_any_element(),
            State::Missing { can_transcribe } => {
                let can_transcribe = *can_transcribe;
                self.message(Ph::FileText, t(cx, "transcript.none"), cx)
                    .when(can_transcribe, |col| {
                        col.child(
                            Button::new("transcribe")
                                .icon(Ph::Sparkle)
                                .label(t(cx, "transcript.generate"))
                                .outline()
                                .small()
                                .loading(self.requesting)
                                .on_click(
                                    cx.listener(|view, _, window, cx| view.transcribe(window, cx)),
                                ),
                        )
                    })
                    .into_any_element()
            }
            State::Text(paragraphs) => {
                let paragraphs = paragraphs.clone();
                let muted = cx.theme().foreground;
                list(self.list.clone(), move |i, _, _| {
                    div()
                        .w_full()
                        .pb_3()
                        .text_sm()
                        .text_color(muted)
                        .child(paragraphs.get(i).cloned().unwrap_or_default())
                        .into_any_element()
                })
                .size_full()
                .into_any_element()
            }
            State::Timed(cues) => {
                let cues = cues.clone();
                let current = self.current_line(cx);
                let episode = self.episode.clone();
                let playing_this =
                    episode.as_ref().map(|e| e.episode_id) == self.player.read(cx).current_id();
                let theme = cx.theme().clone();
                list(self.list.clone(), move |i, _, _| {
                    let Some(cue) = cues.get(i) else {
                        return div().into_any_element();
                    };
                    let active = current == Some(i);
                    // Name the speaker when it changes.
                    let speaker = cue
                        .speaker
                        .clone()
                        .filter(|s| i == 0 || cues[i - 1].speaker.as_ref() != Some(s));
                    let start = Duration::from_secs_f64(cue.start.max(0.0));
                    let episode = episode.clone();
                    h_flex()
                        .id(("cue", i))
                        .w_full()
                        .items_start()
                        .gap_4()
                        .px_3()
                        .py_1p5()
                        .rounded(theme.radius)
                        .cursor_pointer()
                        .when(active, |row| row.bg(theme.list_active))
                        .hover(|row| row.bg(theme.list_hover))
                        .on_click(move |_, _, cx| seek(episode.as_ref(), playing_this, start, cx))
                        .child(
                            div()
                                .w(px(56.))
                                .flex_shrink_0()
                                .pt(px(1.))
                                .text_xs()
                                .text_color(if active {
                                    accent
                                } else {
                                    theme.muted_foreground
                                })
                                .child(clock(start.as_secs())),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .when_some(speaker, |col, speaker| {
                                    col.child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.muted_foreground)
                                            .child(speaker),
                                    )
                                })
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(if active {
                                            theme.foreground
                                        } else {
                                            theme.foreground.opacity(0.85)
                                        })
                                        .when(active, |d| d.font_weight(FontWeight::MEDIUM))
                                        .child(cue.text.clone()),
                                ),
                        )
                        .into_any_element()
                })
                .size_full()
                .into_any_element()
            }
        }
    }
}

/// `PINEPODS_DEV_TAB=transcript` opens the episode page and Now Playing on the
/// transcript, for development and screenshots.
pub fn dev_tab_is_transcript() -> bool {
    std::env::var("PINEPODS_DEV_TAB").is_ok_and(|tab| tab == "transcript")
}

/// Jumps to a line: seeks when this episode is playing, else starts it there.
fn seek(episode: Option<&Episode>, playing_this: bool, at: Duration, cx: &mut App) {
    let Some(session) = cx.try_global::<Session>() else {
        return;
    };
    if playing_this {
        let _ = session.playback().seek(at);
    } else if let Some(episode) = episode {
        let _ = session.playback().play_episode_from(episode.clone(), at);
    }
}
