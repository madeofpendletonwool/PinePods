//! Listening notes: marks at a moment, highlights of a stretch, and notes about a
//! whole episode or podcast.

use std::future::Future;
use std::time::Duration;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::EpisodeKey;
use pinepods_core::api::library::{Note, NotesQuery};

use crate::i18n::t;
use crate::icons::Ph;
use crate::session::Session;
use crate::ui::request::{ask, http, load, send};
use crate::ui::{Labelled as _, Loadable, clock};

/// Changes when a note was made, changed or deleted, so views showing notes reload.
#[derive(Default)]
pub struct NotesChanged;

impl Global for NotesChanged {}

/// `1:23`, `1:02:03` or plain seconds.
fn parse_time(text: &str) -> Option<f64> {
    let parts: Vec<f64> = text
        .trim()
        .split(':')
        .map(|p| p.trim().parse::<f64>().ok().filter(|n| *n >= 0.0))
        .collect::<Option<_>>()?;
    match parts.as_slice() {
        [s] => Some(*s),
        [m, s] if *s < 60.0 => Some(m * 60.0 + s),
        [h, m, s] if *m < 60.0 && *s < 60.0 => Some(h * 3600.0 + m * 60.0 + s),
        _ => None,
    }
}

/// The player's episode and position. A live stream has no moments to come back to.
fn playing_now(cx: &App) -> Option<(EpisodeKey, Option<f64>)> {
    let state = cx.try_global::<Session>()?.playback().get_state();
    let episode = state.current_episode?;
    let at = (!state.live).then(|| state.current_position.as_secs_f64().floor());
    Some((episode.key(), at))
}

/// Marks the moment playing now, then opens it to write something.
pub fn mark_now(window: &mut Window, cx: &mut App) {
    let Some((key, at)) = playing_now(cx) else {
        return;
    };
    let Some(at) = at else {
        edit(Draft::about(Some(key), None), window, cx);
        return;
    };
    let http = http(cx);
    ask(
        window,
        cx,
        async move { http.add_note(Some(key), None, Some(at), None, "").await },
        |note, window, cx| {
            cx.set_global(NotesChanged);
            edit(Draft::of(&note), window, cx);
        },
    );
}

/// Keeps a stretch of an episode.
pub fn highlight(key: EpisodeKey, start: f64, end: f64, window: &mut Window, cx: &mut App) {
    let http = http(cx);
    ask(
        window,
        cx,
        async move {
            http.add_note(Some(key), None, Some(start), Some(end), "")
                .await
        },
        |note, window, cx| {
            cx.set_global(NotesChanged);
            edit(Draft::of(&note), window, cx);
        },
    );
}

/// A note being written: one that exists, or a new one about an episode or podcast.
#[derive(Clone)]
pub struct Draft {
    id: Option<i64>,
    episode: Option<EpisodeKey>,
    podcast: Option<i64>,
    start: Option<f64>,
    end: Option<f64>,
    text: String,
}

impl Draft {
    pub fn about(episode: Option<EpisodeKey>, podcast: Option<i64>) -> Self {
        Self {
            id: None,
            episode,
            podcast,
            start: None,
            end: None,
            text: String::new(),
        }
    }

    pub fn of(note: &Note) -> Self {
        Self {
            id: Some(note.note_id),
            episode: note.episode(),
            podcast: note.podcast_id,
            start: note.start,
            end: note.end,
            text: note.text.clone(),
        }
    }
}

pub fn edit(draft: Draft, window: &mut Window, cx: &mut App) {
    let title = t(
        cx,
        match (draft.start, draft.end, draft.id) {
            (None, _, None) => "notes.add",
            (None, _, _) => "notes.note",
            (_, None, _) => "notes.mark",
            _ => "notes.highlight",
        },
    );
    let editor = cx.new(|cx| Editor::new(draft, window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(title.clone())
            .w(px(480.))
            .child(editor.clone())
    });
}

struct Editor {
    draft: Draft,
    start: Entity<InputState>,
    end: Entity<InputState>,
    text: Entity<TextareaState>,
    error: Option<SharedString>,
}

impl Editor {
    fn new(draft: Draft, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let time = |at: Option<f64>, window: &mut Window, cx: &mut Context<Self>| {
            let value = at.map(|s| clock(s as u64)).unwrap_or_default();
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("0:00")
                    .default_value(value)
            })
        };
        let start = time(draft.start, window, cx);
        let end = time(draft.end, window, cx);
        let text = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 10)
                .placeholder(t(cx, "notes.placeholder"))
                .default_value(draft.text.clone())
        });
        text.update(cx, |text, cx| text.focus(window, cx));
        Self {
            draft,
            start,
            end,
            text,
            error: None,
        }
    }

    /// The times typed: `Err` with what's wrong.
    fn times(&self, cx: &App) -> Result<(Option<f64>, Option<f64>), &'static str> {
        if self.draft.start.is_none() {
            return Ok((None, None));
        }
        let start = parse_time(&self.start.read(cx).value()).ok_or("notes.bad_time")?;
        let end = self.end.read(cx).value();
        if end.trim().is_empty() {
            return Ok((Some(start), None));
        }
        let end = parse_time(&end).ok_or("notes.bad_time")?;
        if end <= start {
            return Err("notes.end_first");
        }
        Ok((Some(start), Some(end)))
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.text.read(cx).value().trim().to_string();
        let (start, end) = match self.times(cx) {
            Ok(times) => times,
            Err(key) => {
                self.error = Some(t(cx, key));
                cx.notify();
                return;
            }
        };
        if start.is_none() && text.is_empty() {
            self.error = Some(t(cx, "notes.empty_note"));
            cx.notify();
            return;
        }
        let http = http(cx);
        let Draft {
            id,
            episode,
            podcast,
            ..
        } = self.draft;
        send(
            window,
            cx,
            async move {
                match id {
                    Some(id) => http.update_note(id, start, end, &text).await,
                    None => http
                        .add_note(episode, podcast, start, end, &text)
                        .await
                        .map(|_| ()),
                }
            },
            |view: &mut Self, result, window, cx| match result {
                Ok(()) => {
                    cx.set_global(NotesChanged);
                    window.close_dialog(cx);
                }
                Err(e) => view.error = Some(e),
            },
        );
    }

    /// A time field with a button that fills in where the player is.
    fn time_field(
        &self,
        id: &'static str,
        label: &str,
        input: &Entity<InputState>,
        cx: &mut Context<Self>,
    ) -> Div {
        let here = playing_now(cx)
            .filter(|(key, _)| Some(*key) == self.draft.episode)
            .and_then(|(_, at)| at);
        let target = input.clone();
        v_flex()
            .flex_1()
            .gap_1()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(cx.theme().muted_foreground)
                    .child(t(cx, label)),
            )
            .child(
                h_flex()
                    .gap_1()
                    .child(div().flex_1().child(Input::new(input).small()))
                    .when(here.is_some(), |row| {
                        row.child(
                            Button::new(id)
                                .icon(Ph::Crosshair)
                                .ghost()
                                .small()
                                .labelled(t(cx, "notes.use_position"))
                                .on_click(move |_, window, cx| {
                                    let Some((_, Some(at))) = playing_now(cx) else {
                                        return;
                                    };
                                    target.update(cx, |input, cx| {
                                        input.set_value(clock(at as u64), window, cx)
                                    });
                                }),
                        )
                    }),
            )
    }
}

impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let timed = self.draft.start.is_some();
        let (start, end) = (self.start.clone(), self.end.clone());
        let id = self.draft.id;
        v_flex()
            .gap_3()
            .when(timed, |col| {
                col.child(
                    h_flex()
                        .gap_4()
                        .child(self.time_field("note-start", "notes.start", &start, cx))
                        .child(self.time_field("note-end", "notes.end", &end, cx)),
                )
            })
            .child(Textarea::new(&self.text))
            .children(
                self.error
                    .clone()
                    .map(|e| div().text_sm().text_color(cx.theme().danger).child(e)),
            )
            .child(
                h_flex()
                    .gap_2()
                    .when_some(id, |row, id| {
                        row.child(
                            Button::new("delete-note")
                                .icon(Ph::Trash)
                                .label(t(cx, "notes.delete"))
                                .ghost()
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    delete(id, window, cx);
                                }),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        Button::new("cancel-note")
                            .label(t(cx, "common.cancel"))
                            .ghost()
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("save-note")
                            .label(t(cx, "account.save"))
                            .primary()
                            .on_click(cx.listener(|view, _, window, cx| view.save(window, cx))),
                    ),
            )
    }
}

fn delete(id: i64, window: &mut Window, cx: &mut App) {
    let http = http(cx);
    ask(
        window,
        cx,
        async move { http.delete_note(id).await },
        |(), window, cx| {
            cx.set_global(NotesChanged);
            window.push_notification(Notification::success(t(cx, "notes.deleted")), cx);
        },
    );
}

/// Plays a note's episode from its moment.
fn play(note: &Note, cx: &mut App) {
    let (Some(key), Some(start)) = (note.episode(), note.start) else {
        return;
    };
    let session = cx.global::<Session>();
    let at = Duration::from_secs_f64(start.max(0.0));
    let state = session.playback().get_state();
    if state.current_episode.as_ref().map(|e| e.key()) == Some(key) {
        let _ = session.playback().seek(at);
        let _ = session.playback().resume();
        return;
    }
    let api = session.api();
    let playback = session.playback().clone();
    crate::runtime::RUNTIME.spawn(async move {
        match api.get_episode_metadata(key).await {
            Ok(episode) => {
                let _ = playback.play_episode_from(episode, at);
            }
            Err(e) => tracing::warn!("couldn't open the note's episode: {e}"),
        }
    });
}

/// Asks where to put `contents` once the server has made them.
pub fn save_as(
    name: String,
    request: impl Future<Output = pinepods_core::api::ApiResult<Vec<u8>>> + Send + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let dir = std::env::home_dir().unwrap_or_default();
    let chosen = cx.prompt_for_new_path(&dir, Some(&name));
    window
        .spawn(cx, async move |cx| {
            let Ok(Ok(Some(path))) = chosen.await else {
                return;
            };
            cx.update(|window, cx| {
                window.push_notification(Notification::info(t(cx, "notes.saving")), cx);
                ask(
                    window,
                    cx,
                    async move {
                        let bytes = request.await?;
                        tokio::fs::write(&path, bytes).await?;
                        Ok(())
                    },
                    |(), window, cx| {
                        window
                            .push_notification(Notification::success(t(cx, "notes.saved_file")), cx)
                    },
                );
            })
            .ok();
        })
        .detach();
}

/// One note: when, what was said, what was written, and its actions.
pub fn note_row(note: &Note, cx: &App) -> AnyElement {
    let theme = cx.theme().clone();
    let accent = crate::theme::accent(cx);
    let id = note.note_id as u64;
    let when: Option<SharedString> = note.start.map(|start| match note.end {
        Some(end) => format!("{} – {}", clock(start as u64), clock(end as u64)).into(),
        None => clock(start as u64).into(),
    });
    let icon = match (note.start, note.end) {
        (None, _) => Ph::NotePencil,
        (_, None) => Ph::Flag,
        _ => Ph::Highlighter,
    };
    let playable = note.available && note.start.is_some();
    let (to_play, to_edit, to_save) = (note.clone(), Draft::of(note), note.clone());
    let is_highlight = note.end.is_some() && note.available;
    let said = note.transcript.clone().filter(|s| !s.trim().is_empty());
    h_flex()
        .id(("note", id))
        .w_full()
        .items_start()
        .gap_3()
        .px_3()
        .py_2p5()
        .rounded(theme.radius_lg)
        .hover(|row| row.bg(theme.list_hover))
        .child(
            Icon::new(icon)
                .small()
                .mt(px(2.))
                .text_color(theme.muted_foreground),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .when_some(when, |col, when| {
                    col.child(h_flex().child(if playable {
                        Button::new(("play-note", id))
                            .icon(Icon::new(Ph::Play).size(px(12.)))
                            .label(when)
                            .xsmall()
                            .outline()
                            .rounded_full()
                            .text_color(accent)
                            .on_click(move |_, _, cx| play(&to_play, cx))
                            .into_any_element()
                    } else {
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(when)
                            .into_any_element()
                    }))
                })
                .when(!note.text.is_empty(), |col| {
                    col.child(div().text_sm().child(note.text.clone()))
                })
                .when_some(said, |col, said| {
                    col.child(
                        div()
                            .pl_3()
                            .border_l_2()
                            .border_color(accent.opacity(0.4))
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .line_clamp(4)
                            .child(said),
                    )
                }),
        )
        .when(is_highlight, |row| {
            row.child(
                Button::new(("note-audio", id))
                    .icon(Ph::DownloadSimple)
                    .ghost()
                    .small()
                    .labelled(t(cx, "notes.save_audio"))
                    .on_click(move |_, window, cx| {
                        let http = http(cx);
                        let id = to_save.note_id;
                        let start = clock(to_save.start.unwrap_or(0.0) as u64).replace(':', "-");
                        save_as(
                            format!("highlight-{start}.mp3"),
                            async move { http.note_audio(id).await },
                            window,
                            cx,
                        )
                    }),
            )
        })
        .child(
            Button::new(("edit-note", id))
                .icon(Ph::PencilSimple)
                .ghost()
                .small()
                .labelled(t(cx, "notes.edit"))
                .on_click(move |_, window, cx| edit(to_edit.clone(), window, cx)),
        )
        .into_any_element()
}

/// "My notes" on an episode's or podcast's page.
pub struct NotesSection {
    query: NotesQuery,
    notes: Loadable<Vec<Note>>,
    _load: Task<()>,
    _changed: Subscription,
}

impl NotesSection {
    pub fn episode(episode: EpisodeKey, cx: &mut Context<Self>) -> Self {
        Self::new(
            NotesQuery {
                episode: Some(episode),
                limit: 200,
                ..Default::default()
            },
            cx,
        )
    }

    pub fn podcast(podcast: i64, cx: &mut Context<Self>) -> Self {
        Self::new(
            NotesQuery {
                podcast_id: Some(podcast),
                limit: 200,
                ..Default::default()
            },
            cx,
        )
    }

    fn new(query: NotesQuery, cx: &mut Context<Self>) -> Self {
        let mut section = Self {
            query,
            notes: Loadable::Loading,
            _load: Task::ready(()),
            _changed: cx.observe_global::<NotesChanged>(|section, cx| section.load(cx)),
        };
        section.load(cx);
        section
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        if crate::offline::is_offline(cx) {
            self.notes = Loadable::Failed(SharedString::default());
            return;
        }
        let (http, query) = (http(cx), self.query.clone());
        self._load = load(
            cx,
            async move { http.notes(&query).await },
            |section: &mut Self, result, _| {
                section.notes = match result {
                    Ok(notes) => Loadable::Ready(notes.notes),
                    Err(e) => Loadable::Failed(e),
                }
            },
        );
    }

    /// False on a server without notes, or before they've arrived.
    pub fn available(&self) -> bool {
        matches!(self.notes, Loadable::Ready(_))
    }

    pub fn is_empty(&self) -> bool {
        !matches!(&self.notes, Loadable::Ready(n) if !n.is_empty())
    }
}

impl Render for NotesSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Loadable::Ready(notes) = &self.notes else {
            return div().into_any_element();
        };
        let draft = Draft::about(self.query.episode, self.query.podcast_id);
        v_flex()
            .child(
                crate::ui::section_title(t(cx, "notes.mine"), cx)
                    .pt_8()
                    .pb_2(),
            )
            .children(notes.iter().map(|n| note_row(n, cx)))
            .child(
                h_flex().pt_2().child(
                    Button::new("add-note")
                        .icon(Ph::NotePencil)
                        .label(t(cx, "notes.add"))
                        .outline()
                        .small()
                        .on_click(move |_, window, cx| edit(draft.clone(), window, cx)),
                ),
            )
            .into_any_element()
    }
}

/// The export button of the Notes page.
pub fn export_button(cx: &App) -> impl IntoElement {
    Button::new("export-notes")
        .icon(Ph::Export)
        .label(t(cx, "notes.export"))
        .ghost()
        .small()
        .dropdown_menu(|menu, _, cx| {
            [
                ("md", "notes.export_markdown"),
                ("json", "notes.export_json"),
            ]
            .into_iter()
            .fold(menu, |menu, (format, key)| {
                menu.item(
                    PopupMenuItem::new(t(cx, key)).on_click(move |_, window, cx| {
                        let http = http(cx);
                        save_as(
                            format!("pinepods-notes.{format}"),
                            async move { http.export_notes(format).await },
                            window,
                            cx,
                        )
                    }),
                )
            })
        })
}

#[cfg(test)]
mod tests {
    use super::parse_time;

    #[test]
    fn reads_times() {
        assert_eq!(parse_time("90"), Some(90.0));
        assert_eq!(parse_time(" 1:23 "), Some(83.0));
        assert_eq!(parse_time("1:02:03"), Some(3723.0));
        for bad in ["", "1:", "1:75", "a", "-5", "1:2:3:4"] {
            assert_eq!(parse_time(bad), None, "{bad}");
        }
    }
}
