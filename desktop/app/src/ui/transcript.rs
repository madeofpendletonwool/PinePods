//! An episode's transcripts: the one the user uploaded, the one its feed links to and
//! the one the server made. Timed lines light up as the episode plays, jump there when
//! clicked and can be kept as highlights.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::{Api, Episode, EpisodeKey, StoredTranscript};
use pinepods_core::transcript::{self, Cue, Transcript};

use crate::i18n::{t, tf};
use crate::icons::Ph;
use crate::session::Session;
use crate::ui::player::Player;
use crate::ui::request::{http, load, send};
use crate::ui::{Labelled as _, clock, segmented};

/// After scrolling by hand, how long before following the episode again.
const HANDS_OFF: Duration = Duration::from_secs(6);

/// The server's limit for an upload.
const MAX_UPLOAD: u64 = 5 * 1024 * 1024;

/// Where a transcript came from, in the order they're offered.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Origin {
    Uploaded,
    BuiltIn,
    Made,
}

impl Origin {
    fn label(self) -> &'static str {
        match self {
            Self::Uploaded => "transcript.uploaded",
            Self::BuiltIn => "transcript.built_in",
            Self::Made => "transcript.ai",
        }
    }
}

/// Everything there is for an episode.
#[derive(Default)]
struct Found {
    transcripts: Vec<(Origin, Transcript)>,
    /// The server is making one.
    generating: bool,
    can_transcribe: bool,
    can_upload: bool,
}

enum State {
    Loading,
    Ready(Found),
    Failed(SharedString),
}

/// The lines on screen.
#[derive(Clone)]
enum Lines {
    Timed(Rc<Vec<Cue>>),
    Text(Rc<Vec<String>>),
}

impl Lines {
    fn len(&self) -> usize {
        match self {
            Self::Timed(cues) => cues.len(),
            Self::Text(paragraphs) => paragraphs.len(),
        }
    }

    fn text(&self, line: usize) -> &str {
        match self {
            Self::Timed(cues) => cues.get(line).map_or("", |c| &c.text),
            Self::Text(paragraphs) => paragraphs.get(line).map_or("", |p| p),
        }
    }
}

pub struct TranscriptView {
    episode: Option<Episode>,
    state: State,
    shown: Origin,
    lines: Lines,
    player: Entity<Player>,
    list: ListState,
    /// Keep the playing line in view (in Now Playing).
    follow: bool,
    /// The line last scrolled to, so following only moves when the line changes.
    followed: Option<usize>,
    scrolled_by_hand: Rc<Cell<Option<Instant>>>,
    requesting: bool,
    /// The first and last line of a highlight being picked.
    picked: Option<(usize, usize)>,
    find: Option<Entity<InputState>>,
    /// The lines with what's being looked for, and which one we're on.
    matches: Rc<Vec<usize>>,
    at_match: usize,
    _load: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl TranscriptView {
    pub fn new(player: Entity<Player>, follow: bool, cx: &mut Context<Self>) -> Self {
        let _subscriptions = vec![cx.observe(&player, |view, _, cx| {
            view.follow_along(cx);
            cx.notify();
        })];
        let list = ListState::new(0, ListAlignment::Top, px(400.));
        let scrolled_by_hand = Rc::new(Cell::new(None));
        let marker = scrolled_by_hand.clone();
        list.set_scroll_handler(move |_, _, _| marker.set(Some(Instant::now())));
        Self {
            episode: None,
            state: State::Loading,
            shown: Origin::BuiltIn,
            lines: Lines::Text(Rc::default()),
            player,
            list,
            follow,
            followed: None,
            scrolled_by_hand,
            requesting: false,
            picked: None,
            find: None,
            matches: Rc::default(),
            at_match: 0,
            _load: Task::ready(()),
            _subscriptions,
        }
    }

    /// Shows `episode`'s transcript, fetching it unless it's already the one shown.
    pub fn set_episode(&mut self, episode: Episode, cx: &mut Context<Self>) {
        let same = self.episode.as_ref().map(Episode::key) == Some(episode.key());
        // Keep the fuller copy (an episode page fills in its details later).
        self.episode = Some(episode);
        if !same {
            self.reload(cx);
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.episode.as_ref().map(Episode::key) else {
            return;
        };
        self.state = State::Loading;
        self.set_lines(Lines::Text(Rc::default()), cx);
        let api = cx.global::<Session>().api();
        self._load = load(
            cx,
            async move { Ok(find_all(api, key).await) },
            move |view: &mut Self, found, cx| {
                view.state = match found {
                    Ok(found) => {
                        let first = found.transcripts.first().map(|(origin, _)| *origin);
                        view.state = State::Ready(found);
                        if let Some(origin) = first {
                            view.show(origin, cx);
                        }
                        return;
                    }
                    Err(e) => State::Failed(e),
                };
            },
        );
    }

    fn show(&mut self, origin: Origin, cx: &mut Context<Self>) {
        let State::Ready(found) = &self.state else {
            return;
        };
        let Some((_, transcript)) = found.transcripts.iter().find(|(o, _)| *o == origin) else {
            return;
        };
        let lines = match transcript {
            Transcript::Timed(cues) => Lines::Timed(Rc::new(cues.clone())),
            Transcript::Text(paragraphs) => Lines::Text(Rc::new(paragraphs.clone())),
        };
        self.shown = origin;
        self.set_lines(lines, cx);
    }

    fn set_lines(&mut self, lines: Lines, cx: &mut Context<Self>) {
        self.followed = None;
        self.picked = None;
        self.list.reset(lines.len());
        self.lines = lines;
        self.look(cx);
        self.follow_along(cx);
        cx.notify();
    }

    /// Whether there's anything to show: a transcript, one on its way, or the offer
    /// to make or add one.
    pub fn has_content(&self) -> bool {
        match &self.state {
            State::Loading => true,
            State::Ready(found) => {
                !found.transcripts.is_empty()
                    || found.generating
                    || found.can_transcribe
                    || found.can_upload
            }
            State::Failed(_) => false,
        }
    }

    /// The line playing now, when this episode is the one playing.
    fn current_line(&self, cx: &App) -> Option<usize> {
        // While loading, the list may still be sized for nothing.
        if self.list.item_count() == 0 {
            return None;
        }
        let Lines::Timed(cues) = &self.lines else {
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
        if !self.follow || self.picked.is_some() || !self.matches.is_empty() {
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
            self.scroll_to(line);
        }
    }

    /// Brings a line up, with a couple of lines of what came before it.
    fn scroll_to(&self, line: usize) {
        self.list.scroll_to(ListOffset {
            item_ix: line.saturating_sub(2),
            offset_in_item: px(0.),
        });
    }

    fn needle(&self, cx: &App) -> String {
        self.find
            .as_ref()
            .map(|find| find.read(cx).value().trim().to_string())
            .unwrap_or_default()
    }

    /// Looks for what's typed in the find box.
    fn look(&mut self, cx: &mut Context<Self>) {
        let needle = self.needle(cx);
        let matches: Vec<usize> = if needle.is_empty() {
            Vec::new()
        } else {
            (0..self.lines.len())
                .filter(|i| !occurrences(self.lines.text(*i), &needle).is_empty())
                .collect()
        };
        self.matches = Rc::new(matches);
        self.at_match = 0;
        if let Some(line) = self.matches.first() {
            self.scroll_to(*line);
        }
        cx.notify();
    }

    fn step(&mut self, back: bool, cx: &mut Context<Self>) {
        let count = self.matches.len();
        if count == 0 {
            return;
        }
        self.at_match = (self.at_match + if back { count - 1 } else { 1 }) % count;
        self.scroll_to(self.matches[self.at_match]);
        cx.notify();
    }

    fn transcribe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.episode.as_ref().map(|e| e.episode_id) else {
            return;
        };
        if self.requesting {
            return;
        }
        self.requesting = true;
        cx.notify();
        let api = cx.global::<Session>().api();
        send(
            window,
            cx,
            async move { api.transcribe_episode(id, false).await },
            |view: &mut Self, result, window, cx| {
                view.requesting = false;
                match result {
                    Ok(()) => {
                        if let State::Ready(found) = &mut view.state {
                            found.generating = true;
                        }
                        window.push_notification(
                            Notification::success(t(cx, "transcript.started")),
                            cx,
                        );
                    }
                    Err(e) => crate::ui::request::notify_error(e, window, cx),
                }
            },
        );
    }

    /// Asks for a file and sends it.
    fn upload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.episode.as_ref().map(|e| e.episode_id) else {
            return;
        };
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t(cx, "transcript.upload")),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            this.update_in(cx, |view, window, cx| {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let known = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| ["srt", "vtt", "txt"].contains(&&*e.to_ascii_lowercase()));
                let small = std::fs::metadata(&path).is_ok_and(|m| m.len() <= MAX_UPLOAD);
                if !known || !small {
                    let key = if known {
                        "transcript.too_big"
                    } else {
                        "transcript.wrong_type"
                    };
                    window.push_notification(Notification::error(t(cx, key)), cx);
                    return;
                }
                view.requesting = true;
                cx.notify();
                let http = http(cx);
                send(
                    window,
                    cx,
                    async move {
                        let bytes = tokio::fs::read(&path).await?;
                        http.upload_transcript(id, &name, bytes).await
                    },
                    |view: &mut Self, result, window, cx| {
                        view.requesting = false;
                        match result {
                            Ok(_) => {
                                window.push_notification(
                                    Notification::success(t(cx, "transcript.upload_done")),
                                    cx,
                                );
                                view.reload(cx);
                            }
                            Err(e) => crate::ui::request::notify_error(e, window, cx),
                        }
                    },
                );
            })
            .ok();
        })
        .detach();
    }

    /// Saves the server's transcript as a file.
    fn export(&mut self, format: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(episode) = &self.episode else {
            return;
        };
        let id = episode.episode_id;
        let title: String = episode
            .episode_title
            .chars()
            .map(|c| if "/\\:*?\"<>|".contains(c) { ' ' } else { c })
            .take(100)
            .collect();
        let name = format!("{}.{format}", title.trim());
        let dir = std::env::home_dir().unwrap_or_else(|| ".".into());
        let chosen = cx.prompt_for_new_path(&dir, Some(&name));
        let http = http(cx);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else {
                return;
            };
            this.update_in(cx, |_, window, cx| {
                crate::ui::request::ask(
                    window,
                    cx,
                    async move {
                        let file = http.transcript_file(id, format).await?;
                        Ok(tokio::fs::write(&path, file).await?)
                    },
                    |(), window, cx| {
                        crate::ui::request::notify_done("transcript.exported", window, cx)
                    },
                )
            })
            .ok();
        })
        .detach();
    }

    fn remove_upload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.episode.as_ref().map(|e| e.episode_id) else {
            return;
        };
        let http = http(cx);
        send(
            window,
            cx,
            async move { http.remove_uploaded_transcript(id).await },
            |view: &mut Self, result, window, cx| match result {
                Ok(_) => view.reload(cx),
                Err(e) => crate::ui::request::notify_error(e, window, cx),
            },
        );
    }

    /// Starts a highlight at a line, or takes it up to one.
    fn pick(&mut self, line: usize, cx: &mut Context<Self>) {
        self.picked = Some(match self.picked {
            Some((from, to)) if from == to => (from.min(line), from.max(line)),
            _ => (line, line),
        });
        cx.notify();
    }

    fn make_highlight(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some((from, to)), Lines::Timed(cues), Some(episode)) =
            (self.picked.take(), &self.lines, &self.episode)
        else {
            return;
        };
        let start = cues[from].start;
        // Some files leave out when a line ends; the next one starting is as good.
        let end = cues
            .get(to + 1)
            .map(|next| next.start)
            .unwrap_or(cues[to].end)
            .max(cues[to].end);
        crate::ui::notes::highlight(episode.key(), start, end.max(start + 1.0), window, cx);
        cx.notify();
    }

    fn message(&self, icon: Ph, text: SharedString, cx: &App) -> Div {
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

    /// Nothing to read yet: why, and what can be done about it.
    fn nothing(&self, found: &Found, cx: &mut Context<Self>) -> AnyElement {
        let (icon, text) = if found.generating {
            (Ph::HourglassMedium, "transcript.generating")
        } else {
            (Ph::FileText, "transcript.none")
        };
        self.message(icon, t(cx, text), cx)
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_center()
                    .gap_2()
                    .when(found.can_transcribe && !found.generating, |row| {
                        row.child(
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
                    .when(found.can_upload, |row| {
                        row.child(
                            Button::new("upload-transcript")
                                .icon(Ph::UploadSimple)
                                .label(t(cx, "transcript.upload"))
                                .outline()
                                .small()
                                .loading(self.requesting)
                                .on_click(
                                    cx.listener(|view, _, window, cx| view.upload(window, cx)),
                                ),
                        )
                    }),
            )
            .into_any_element()
    }

    /// The find box, which transcript is shown, and what can be done with it.
    fn toolbar(&self, found: &Found, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let origins: Vec<Origin> = found.transcripts.iter().map(|(o, _)| *o).collect();
        let selected = origins.iter().position(|o| *o == self.shown).unwrap_or(0);
        let uploaded = origins.contains(&Origin::Uploaded);
        let made = origins.contains(&Origin::Made);
        let can_make =
            found.can_transcribe && !found.generating && !origins.contains(&Origin::Made);
        let searching = !self.needle(cx).is_empty();
        let count = self.matches.len();
        let labels = origins.iter().map(|o| t(cx, o.label())).collect();
        h_flex()
            .pb_2()
            .gap_2()
            .when_some(self.find.clone(), |row, find| {
                row.child(
                    div().flex_1().min_w(px(120.)).max_w(px(260.)).child(
                        Input::new(&find)
                            .small()
                            .prefix(Icon::new(Ph::MagnifyingGlass).small())
                            .cleanable(true),
                    ),
                )
            })
            .when(searching, |row| {
                let step = |id: &'static str, icon: Ph, label: &str, back: bool| {
                    Button::new(id)
                        .icon(icon)
                        .ghost()
                        .xsmall()
                        .labelled(t(cx, label))
                        .on_click(cx.listener(move |view, _, _, cx| view.step(back, cx)))
                };
                row.child(div().text_xs().text_color(muted).child(format!(
                    "{}/{count}",
                    if count == 0 { 0 } else { self.at_match + 1 }
                )))
                .child(step(
                    "find-back",
                    Ph::CaretUp,
                    "transcript.previous_match",
                    true,
                ))
                .child(step(
                    "find-next",
                    Ph::CaretDown,
                    "transcript.next_match",
                    false,
                ))
            })
            .child(div().flex_1())
            .when(origins.len() > 1, |row| {
                row.child(segmented(
                    "transcript-origin",
                    labels,
                    selected,
                    cx.listener(move |view, index: &usize, _, cx| view.show(origins[*index], cx)),
                    cx,
                ))
            })
            .when(found.can_upload || can_make || made, |row| {
                let view = cx.entity().downgrade();
                let can_upload = found.can_upload;
                row.child(
                    Button::new("transcript-more")
                        .icon(Ph::DotsThree)
                        .ghost()
                        .small()
                        .labelled(t(cx, "common.more"))
                        .dropdown_menu(move |menu, _, cx| {
                            let act = |key: &str,
                                       icon: Ph,
                                       run: fn(&mut Self, &mut Window, &mut Context<Self>),
                                       cx: &App| {
                                let view = view.clone();
                                PopupMenuItem::new(t(cx, key)).icon(icon).on_click(
                                    move |_, window, cx| {
                                        view.update(cx, |view, cx| run(view, window, cx)).ok();
                                    },
                                )
                            };
                            menu.when(can_make, |menu| {
                                menu.item(act(
                                    "transcript.generate",
                                    Ph::Sparkle,
                                    Self::transcribe,
                                    cx,
                                ))
                            })
                            .when(can_upload, |menu| {
                                menu.item(act(
                                    if uploaded {
                                        "transcript.replace"
                                    } else {
                                        "transcript.upload"
                                    },
                                    Ph::UploadSimple,
                                    Self::upload,
                                    cx,
                                ))
                            })
                            .when(uploaded, |menu| {
                                menu.item(act(
                                    "transcript.remove",
                                    Ph::Trash,
                                    Self::remove_upload,
                                    cx,
                                ))
                            })
                            .when(made, |menu| {
                                let save = Ph::DownloadSimple;
                                menu.separator()
                                    .item(act(
                                        "transcript.export_srt",
                                        save,
                                        |v, window, cx| v.export("srt", window, cx),
                                        cx,
                                    ))
                                    .item(act(
                                        "transcript.export_vtt",
                                        save,
                                        |v, window, cx| v.export("vtt", window, cx),
                                        cx,
                                    ))
                                    .item(act(
                                        "transcript.export_txt",
                                        save,
                                        |v, window, cx| v.export("txt", window, cx),
                                        cx,
                                    ))
                            })
                        }),
                )
            })
    }

    /// The bar that turns the lines picked into a highlight.
    fn pick_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (from, to) = self.picked?;
        let Lines::Timed(cues) = &self.lines else {
            return None;
        };
        let theme = cx.theme();
        let range = format!(
            "{} – {}",
            clock(cues.get(from)?.start as u64),
            clock(cues.get(to)?.end as u64)
        );
        Some(
            h_flex()
                .mt_2()
                .px_3()
                .py_2()
                .gap_2()
                .rounded(theme.radius_lg)
                .bg(theme.muted)
                .child(div().flex_1().min_w_0().text_sm().child(tf(
                    cx,
                    "transcript.picked",
                    &[("range", &range)],
                )))
                .child(
                    Button::new("cancel-highlight")
                        .label(t(cx, "common.cancel"))
                        .ghost()
                        .small()
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.picked = None;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("make-highlight")
                        .icon(Ph::Highlighter)
                        .label(t(cx, "transcript.make_highlight"))
                        .primary()
                        .small()
                        .on_click(
                            cx.listener(|view, _, window, cx| view.make_highlight(window, cx)),
                        ),
                ),
        )
    }

    fn line_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        let lines = self.lines.clone();
        let needle = self.needle(cx);
        let found_line = self.matches.get(self.at_match).copied();
        let current = self.current_line(cx);
        let picked = self.picked;
        let episode = self.episode.clone();
        let playing_this =
            episode.as_ref().map(|e| e.episode_id) == self.player.read(cx).current_id();
        let accent = crate::theme::accent(cx);
        list(self.list.clone(), move |i, _, cx| {
            let theme = cx.theme().clone();
            let marked = |text: &str| {
                let color = theme
                    .warning
                    .opacity(if found_line == Some(i) { 0.6 } else { 0.3 });
                let highlights = occurrences(text, &needle).into_iter().map(|range| {
                    (
                        range,
                        HighlightStyle {
                            background_color: Some(color),
                            ..Default::default()
                        },
                    )
                });
                StyledText::new(text.to_string()).with_highlights(highlights)
            };
            let cue = match &lines {
                Lines::Text(paragraphs) => {
                    return div()
                        .w_full()
                        .pb_3()
                        .text_sm()
                        .children(paragraphs.get(i).map(|p| marked(p)))
                        .into_any_element();
                }
                Lines::Timed(cues) => match cues.get(i) {
                    Some(cue) => cue,
                    None => return div().into_any_element(),
                },
            };
            let active = current == Some(i);
            let chosen = picked.is_some_and(|(from, to)| (from..=to).contains(&i));
            // Name the speaker when it changes.
            let speaker = cue.speaker.clone().filter(|s| match (&lines, i) {
                (Lines::Timed(cues), 1..) => cues[i - 1].speaker.as_ref() != Some(s),
                _ => true,
            });
            let start = Duration::from_secs_f64(cue.start.max(0.0));
            let episode = episode.clone();
            let view = view.clone();
            h_flex()
                .id(("cue", i))
                .group("cue")
                .w_full()
                .items_start()
                .gap_4()
                .px_3()
                .py_1p5()
                .rounded(theme.radius)
                .cursor_pointer()
                .when(active, |row| row.bg(theme.list_active))
                .when(chosen, |row| row.bg(accent.opacity(0.18)))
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
                                .child(marked(&cue.text)),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        // Out of the way until the line is pointed at.
                        .when(!chosen, |d| {
                            d.opacity(0.).group_hover("cue", |d| d.opacity(1.))
                        })
                        .child(
                            Button::new(("pick-line", i))
                                .icon(
                                    Icon::new(Ph::Highlighter)
                                        .when(chosen, |icon| icon.text_color(accent)),
                                )
                                .ghost()
                                .xsmall()
                                .labelled(t(cx, "transcript.pick_line"))
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    view.update(cx, |view, cx| view.pick(i, cx)).ok();
                                }),
                        ),
                )
                .into_any_element()
        })
        .size_full()
        .into_any_element()
    }
}

/// Finds every transcript there is; the user's own first.
async fn find_all(api: Api, key: EpisodeKey) -> Found {
    let mut found = Found::default();
    if key.is_youtube {
        return found;
    }
    let stored = api
        .http()
        .episode_transcripts(key.episode_id)
        .await
        .unwrap_or_else(|e| {
            tracing::debug!("couldn't get the server's transcripts: {e}");
            Default::default()
        });
    found.can_upload = stored.can_upload;
    if let Some(uploaded) = stored.uploaded.and_then(read_stored) {
        found.transcripts.push((Origin::Uploaded, uploaded));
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
                    found.transcripts.push((Origin::BuiltIn, parsed));
                }
            }
            Err(e) => tracing::warn!("couldn't fetch the feed's transcript: {e}"),
        }
    }
    if let Some(made) = stored.made {
        found.generating = made.is_in_progress();
        if made.is_complete()
            && let Some(transcript) = read_stored(made)
        {
            found.transcripts.push((Origin::Made, transcript));
        }
    }
    if !found.transcripts.iter().any(|(o, _)| *o == Origin::Made) {
        found.can_transcribe = api.get_ai_status().await.is_ok_and(|s| s.available);
    }
    found
}

/// A transcript kept by the server, as lines.
fn read_stored(stored: StoredTranscript) -> Option<Transcript> {
    let cues = stored
        .segments
        .as_deref()
        .map(transcript::from_segments)
        .unwrap_or_default();
    if !cues.is_empty() {
        return Some(Transcript::Timed(cues));
    }
    let text = stored.full_text.filter(|t| !t.trim().is_empty())?;
    Some(transcript::parse(&text, "text/plain")).filter(|t| !t.is_empty())
}

/// Where `needle` appears in `text`, ignoring case.
fn occurrences(text: &str, needle: &str) -> Vec<Range<usize>> {
    let needle: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    let mut out = Vec::new();
    if needle.is_empty() {
        return out;
    }
    let mut from = 0;
    while let Some(rest) = text.get(from..).filter(|r| !r.is_empty()) {
        match prefix_length(rest, &needle) {
            Some(length) => {
                out.push(from..from + length);
                from += length;
            }
            None => from += rest.chars().next().map_or(1, char::len_utf8),
        }
    }
    out
}

/// How many bytes of `text` match all of `needle`, if it starts with it.
fn prefix_length(text: &str, needle: &[char]) -> Option<usize> {
    let mut left = needle;
    for (at, c) in text.char_indices() {
        if left.is_empty() {
            return Some(at);
        }
        for lower in c.to_lowercase() {
            left = left.strip_prefix(&[lower])?;
        }
    }
    left.is_empty().then_some(text.len())
}

impl Render for TranscriptView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let accent = crate::theme::accent(cx);
        if self.find.is_none() {
            let find =
                cx.new(|cx| InputState::new(window, cx).placeholder(t(cx, "transcript.find")));
            self._subscriptions
                .push(cx.subscribe(&find, |view, _, event, cx| match event {
                    InputEvent::Change => view.look(cx),
                    InputEvent::PressEnter { shift, .. } => view.step(*shift, cx),
                    _ => {}
                }));
            self.find = Some(find);
        }
        let found = match &self.state {
            State::Loading => {
                return h_flex()
                    .py_8()
                    .justify_center()
                    .child(Spinner::new().color(accent))
                    .into_any_element();
            }
            State::Failed(message) => {
                return self
                    .message(Ph::WarningCircle, message.clone(), cx)
                    .into_any_element();
            }
            State::Ready(found) => found,
        };
        if found.transcripts.is_empty() {
            return self.nothing(found, cx);
        }
        v_flex()
            .size_full()
            .child(self.toolbar(found, cx))
            .child(div().flex_1().min_h_0().child(self.line_list(cx)))
            .children(self.pick_bar(cx))
            .into_any_element()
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

#[cfg(test)]
mod tests {
    use super::occurrences;

    #[test]
    fn finds_words_whatever_their_case() {
        assert_eq!(occurrences("Tea and tea", "tea"), [0..3, 8..11]);
        assert_eq!(occurrences("ÉTÉ été", "été"), [0..5, 6..11]);
        assert_eq!(occurrences("aaa", "aa"), std::slice::from_ref(&(0..2)));
        assert!(occurrences("tea", "").is_empty());
        assert!(occurrences("te", "tea").is_empty());
    }
}
