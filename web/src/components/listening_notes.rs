//! Listening notes: private marks at a moment, highlights over a stretch, and notes on whole
//! episodes and podcasts. One store holds what's loaded per item; the player, its seek bar, the
//! episode and podcast pages and the editor overlay (mounted once at the app root) all use it.

use crate::components::click_events::open_podcast_by_id;
use crate::components::context::{NotificationState, UIState};
use crate::components::gen_funcs::save_bytes;
use crate::components::i18n::use_translation;
use crate::components::labels::{creds, use_signed_in};
use crate::components::modal::{ConfirmModal, Modal, ModalSize};
use crate::components::player_ui::{fmt_time, position_and_rate, seek_to, set_playing};
use crate::components::transcript_hits::play_from;
use crate::requests::notes_req::{self, Note, NoteTarget};
use crate::pages::routes::Route;
use crate::requests::now_playing::speaker_plays_from;
use crate::requests::notify::{toast_error, toast_info};
use crate::requests::pod_req::{call_get_episode_metadata, EpisodeRequest};
use std::collections::HashMap;
use std::rc::Rc;
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;
use yew_router::history::BrowserHistory;
use yew_router::prelude::Link;
use yewdux::prelude::*;

/// The name of a note's podcast, opening its page while it's still in the library.
pub fn podcast_name(note: &Note, class: &'static str) -> Html {
    let name = note.podcast_name.clone().unwrap_or_default();
    match note.podcast_id.filter(|id| note.available && *id > 0) {
        Some(id) => {
            let onclick = Callback::from(move |e: MouseEvent| {
                if let Some((server, api_key, user_id)) = creds() {
                    open_podcast_by_id(server, api_key, user_id, id, BrowserHistory::new(), e);
                }
            });
            html! { <button type="button" class={class} {onclick}>{ name }</button> }
        }
        None => html! { <span class={class}>{ name }</span> },
    }
}

/// What the editor overlay is open for.
#[derive(Clone, PartialEq)]
pub enum Editing {
    /// A new note, stored only once it's saved. The id makes a repeated save harmless.
    New { client_id: String, target: NoteTarget, start: Option<f64>, end: Option<f64>, text: String },
    /// A stored note; `just_added` when the player's button made it a moment ago.
    Stored { note: Note, just_added: bool },
}

#[derive(Default, Clone, PartialEq, Store)]
pub struct NotesState {
    /// The server and user the notes were loaded for.
    owner: Option<(String, i32)>,
    by_item: HashMap<NoteTarget, Rc<Vec<Note>>>,
    /// The server is too old for notes (the desktop app can be newer than its server).
    unsupported: bool,
    /// The server can make clips.
    pub clips: bool,
    editing: Option<Editing>,
    /// Goes up with every change, for the page that lists everything.
    pub changes: u32,
}

impl NotesState {
    pub fn on(&self, target: NoteTarget) -> Option<Rc<Vec<Note>>> {
        self.by_item.get(&target).cloned()
    }
}

fn store() -> Dispatch<NotesState> {
    Dispatch::<NotesState>::global()
}

pub fn error(message: String) {
    toast_error(&Dispatch::<NotificationState>::global(), message);
}

pub fn new_client_id() -> String {
    format!("{:032x}", rand::random::<u128>())
}

/// Load one item's notes. Nothing is shown when that fails: notes are an extra on every page.
fn load(target: NoteTarget) {
    let Some((server, api_key, user_id)) = creds() else { return };
    spawn_local(async move {
        let Ok(notes) = notes_req::call_get_item_notes(&server, &api_key, target).await else { return };
        store().reduce_mut(move |s| {
            let owner = Some((server, user_id));
            if s.owner != owner {
                *s = NotesState { owner, changes: s.changes, ..Default::default() };
            }
            s.unsupported = notes.is_none();
            if let Some(page) = notes {
                s.clips = page.clips;
                s.by_item.insert(target, Rc::new(page.notes));
            }
        });
    });
}

pub fn changed(target: Option<NoteTarget>) {
    store().reduce_mut(|s| s.changes += 1);
    if let Some(target) = target {
        load(target);
    }
}

/// The item's notes, loaded when first needed. None until then, or without server support.
#[hook]
pub fn use_item_notes(target: Option<NoteTarget>) -> Option<Rc<Vec<Note>>> {
    let signed_in = use_signed_in();
    use_effect_with((target, (*signed_in).clone()), |(target, signed_in)| {
        if let (Some(target), true) = (*target, signed_in.is_some()) {
            load(target);
        }
        || ()
    });
    let notes = use_selector_with_deps(
        |s: &NotesState, (target, signed_in)| {
            (s.owner == **signed_in).then(|| target.and_then(|t| s.on(t))).flatten()
        },
        (target, signed_in),
    );
    (*notes).clone()
}

/// What's in the player, and where it is.
pub fn now_playing() -> Option<(NoteTarget, f64)> {
    let ui = Dispatch::<UIState>::global().get();
    let current = ui.currently_playing.as_ref().filter(|c| c.episode_id > 0)?;
    let (position, _, _) = position_and_rate()?;
    Some((NoteTarget::of_episode(current.episode_id, current.is_youtube), position.max(0.0)))
}

/// To the tenth of a second, which is finer than anyone can press a button.
pub fn tenths(seconds: f64) -> f64 {
    (seconds * 10.0).round() / 10.0
}

/// Mark where the player is right now. It's stored at once; the editor then offers to add words
/// or an end while the episode plays on.
pub fn mark_now() {
    let Some((target, position)) = now_playing() else { return };
    if crate::components::hls::playing_live() {
        return open_new(target, None, None);
    }
    let Some((server, api_key, _)) = creds() else { return };
    let (client_id, start) = (new_client_id(), tenths(position));
    spawn_local(async move {
        match notes_req::call_add_note(&server, &api_key, &client_id, target, Some(start), None, "").await {
            Ok(note) => {
                store().reduce_mut(|s| s.editing = Some(Editing::Stored { note, just_added: true }));
                changed(Some(target));
            }
            Err(_) => {
                // Keep the moment: saving from the editor tries again under the same id.
                store().reduce_mut(|s| s.editing = Some(Editing::New { client_id, target, start: Some(start), end: None, text: String::new() }));
            }
        }
    });
}

pub fn open_new(target: NoteTarget, start: Option<f64>, end: Option<f64>) {
    open_draft(target, start, end, String::new());
}

/// A new note that already says something.
pub fn open_draft(target: NoteTarget, start: Option<f64>, end: Option<f64>, text: String) {
    store().reduce_mut(|s| s.editing = Some(Editing::New { client_id: new_client_id(), target, start, end, text }));
}

pub fn open_stored(note: Note) {
    if note.title.is_some() {
        return crate::components::clips::edit(note, false);
    }
    store().reduce_mut(|s| s.editing = Some(Editing::Stored { note, just_added: false }));
}

/// Play the note's episode from `seconds`, loading it into the player if it isn't there.
pub fn play_note(note: &Note, seconds: f64, e: MouseEvent) {
    let (Some(target), Some(episode_id)) = (note.target(), note.episode_id) else { return };
    if speaker_plays_from(episode_id, note.item == "video", seconds) {
        return;
    }
    if now_playing().is_some_and(|(playing, _)| playing == target) {
        seek_to(seconds);
        set_playing(true);
        return;
    }
    let Some((server, api_key, user_id)) = creds() else { return };
    let request = EpisodeRequest { episode_id, user_id, person_episode: false, is_youtube: note.item == "video" };
    spawn_local(async move {
        match call_get_episode_metadata(&server, Some(api_key), &request).await {
            Ok(episode) => play_from(episode, seconds, e),
            Err(e) => error(e.to_string()),
        }
    });
}

/// `1:02:03`, `62:03`, `90` or `90.5` as seconds.
pub fn parse_time(text: &str) -> Option<f64> {
    let parts: Vec<&str> = text.trim().split(':').collect();
    if parts.len() > 3 {
        return None;
    }
    let mut total = 0.0;
    for part in parts {
        let value: f64 = part.trim().parse().ok()?;
        if !value.is_finite() || value < 0.0 {
            return None;
        }
        total = total * 60.0 + value;
    }
    Some(total)
}

/// Seconds for a time field, keeping a tenth when there is one so an unedited field is unchanged.
pub fn time_text(seconds: f64) -> String {
    let tenth = (seconds * 10.0).round() as i64 % 10;
    let whole = fmt_time((seconds * 10.0).round() / 10.0, false);
    if tenth == 0 { whole } else { format!("{whole}.{tenth}") }
}

/// The time or stretch a note covers, as shown in lists.
pub fn span_text(note: &Note) -> Option<String> {
    let start = fmt_time(note.start?, false);
    Some(match note.end {
        Some(end) => format!("{start} – {}", fmt_time(end, false)),
        None => start,
    })
}

/// `(start, end)` of each timed note, for the seek bar.
pub fn spans(notes: &[Note]) -> Vec<(f64, Option<f64>)> {
    notes.iter().filter_map(|n| Some((n.start?, n.end))).collect()
}

/// The player's button: marks the current position without stopping playback.
#[function_component(MarkButton)]
pub fn mark_button() -> Html {
    let (i18n, _) = use_translation();
    let unsupported = use_selector(|s: &NotesState| s.unsupported);
    if *unsupported {
        return html! {};
    }
    let onclick = Callback::from(|e: MouseEvent| {
        e.stop_propagation();
        mark_now();
    });
    let label = AttrValue::from(i18n.t("notes.mark_now"));
    html! {
        <button type="button" class="player-btn" {onclick} title={label.clone()} aria-label={label}>
            <i class="ph ph-flag"></i>
        </button>
    }
}

/// The editor for the note the store names. Mounted once at the app root.
#[function_component(NoteEditorOverlay)]
pub fn note_editor_overlay() -> Html {
    let editing = use_selector(|s: &NotesState| s.editing.clone());
    match (*editing).clone() {
        Some(editing) => {
            let key = match &editing {
                Editing::New { client_id, .. } => client_id.clone(),
                Editing::Stored { note, .. } => note.note_id.to_string(),
            };
            html! { <NoteEditor {key} {editing} /> }
        }
        None => html! {},
    }
}

#[derive(Properties, PartialEq)]
struct NoteEditorProps {
    editing: Editing,
}

#[function_component(NoteEditor)]
fn note_editor(props: &NoteEditorProps) -> Html {
    let (i18n, _) = use_translation();
    let (target, start, end, words) = match &props.editing {
        Editing::New { target, start, end, text, .. } => (Some(*target), *start, *end, text.clone()),
        Editing::Stored { note, .. } => (note.target(), note.start, note.end, note.text.clone()),
    };
    let timed = start.is_some();
    let start_field = use_state(|| start.map(time_text).unwrap_or_default());
    let end_field = use_state(|| end.map(time_text).unwrap_or_default());
    let text = use_state(|| words);
    let problem = use_state(|| None::<String>);
    let busy = use_state(|| false);

    let on_close = Callback::from(|_: ()| store().reduce_mut(|s| s.editing = None));
    let cancel = on_close.reform(|_: MouseEvent| ());

    let on_save = {
        let (start_field, end_field, text) = (start_field.clone(), end_field.clone(), text.clone());
        let (problem, busy, editing) = (problem.clone(), busy.clone(), props.editing.clone());
        let bad_time = i18n.t("notes.bad_time");
        let bad_end = i18n.t("notes.bad_end");
        let needs_text = i18n.t("notes.needs_text");
        Callback::from(move |_: MouseEvent| {
            let (start, end) = if timed {
                let Some(start) = parse_time(&start_field) else {
                    problem.set(Some(bad_time.clone()));
                    return;
                };
                let end = match end_field.trim() {
                    "" => None,
                    value => match parse_time(value) {
                        Some(end) if end > start => Some(end),
                        Some(_) => {
                            problem.set(Some(bad_end.clone()));
                            return;
                        }
                        None => {
                            problem.set(Some(bad_time.clone()));
                            return;
                        }
                    },
                };
                (Some(start), end)
            } else {
                if text.trim().is_empty() {
                    problem.set(Some(needs_text.clone()));
                    return;
                }
                (None, None)
            };
            let Some((server, api_key, _)) = creds() else { return };
            busy.set(true);
            problem.set(None);
            let (problem, busy, editing, text) = (problem.clone(), busy.clone(), editing.clone(), (*text).clone());
            spawn_local(async move {
                let saved = match &editing {
                    Editing::New { client_id, target, .. } => {
                        notes_req::call_add_note(&server, &api_key, client_id, *target, start, end, &text).await
                    }
                    Editing::Stored { note, .. } => {
                        notes_req::call_update_note(&server, &api_key, note.note_id, start, end, &text).await
                    }
                };
                match saved {
                    Ok(_) => {
                        store().reduce_mut(|s| s.editing = None);
                        changed(target);
                    }
                    Err(e) => {
                        problem.set(Some(e.to_string()));
                        busy.set(false);
                    }
                }
            });
        })
    };

    let on_delete = match &props.editing {
        Editing::Stored { note, .. } => {
            let note_id = note.note_id;
            let (problem, busy) = (problem.clone(), busy.clone());
            Some(Callback::from(move |_: MouseEvent| {
                let Some((server, api_key, _)) = creds() else { return };
                busy.set(true);
                let (problem, busy) = (problem.clone(), busy.clone());
                spawn_local(async move {
                    match notes_req::call_delete_note(&server, &api_key, note_id).await {
                        Ok(()) => {
                            store().reduce_mut(|s| s.editing = None);
                            changed(target);
                        }
                        Err(e) => {
                            problem.set(Some(e.to_string()));
                            busy.set(false);
                        }
                    }
                });
            }))
        }
        Editing::New { .. } => None,
    };

    let time_input = |label: String, field: &UseStateHandle<String>, placeholder: String| {
        let oninput = {
            let field = field.clone();
            Callback::from(move |e: InputEvent| field.set(e.target_unchecked_into::<web_sys::HtmlInputElement>().value()))
        };
        // Only the episode in the player has a position to take.
        let use_now = {
            let field = field.clone();
            Callback::from(move |_: MouseEvent| {
                if let Some((playing, position)) = now_playing() {
                    if Some(playing) == target {
                        field.set(time_text(tenths(position)));
                    }
                }
            })
        };
        let playing_here = now_playing().is_some_and(|(playing, _)| Some(playing) == target);
        html! {
            <label class="pm-field ln-time">
                <span class="pm-label">{ label }</span>
                <span class="ln-time-row">
                    <input class="pm-input" type="text" value={(**field).clone()} {placeholder} {oninput} />
                    if playing_here {
                        <button type="button" class="inbox-tool" onclick={use_now}>
                            <i class="ph ph-map-pin-line"></i>{ i18n.t("notes.use_position") }
                        </button>
                    }
                </span>
            </label>
        }
    };

    let (title, icon) = match &props.editing {
        Editing::Stored { just_added: true, .. } => (i18n.t("notes.mark_added"), "ph-flag"),
        Editing::Stored { .. } => (i18n.t("notes.edit"), "ph-note-pencil"),
        Editing::New { end: Some(_), .. } => (i18n.t("notes.new_highlight"), "ph-highlighter"),
        Editing::New { start: Some(_), .. } => (i18n.t("notes.new_mark"), "ph-flag"),
        Editing::New { target: NoteTarget::Podcast(_), .. } => (i18n.t("notes.new_podcast_note"), "ph-note-pencil"),
        Editing::New { .. } => (i18n.t("notes.new_episode_note"), "ph-note-pencil"),
    };
    let oninput = {
        let text = text.clone();
        Callback::from(move |e: InputEvent| text.set(e.target_unchecked_into::<web_sys::HtmlTextAreaElement>().value()))
    };
    let footer = html! {
        <>
            if let Some(onclick) = on_delete {
                <button type="button" class="pm-btn pm-btn--danger ln-delete" {onclick} disabled={*busy}>{ i18n.t("common.delete") }</button>
            }
            <button type="button" class="pm-btn pm-btn--ghost" onclick={cancel}>{ i18n.t("common.close") }</button>
            <button type="button" class="pm-btn pm-btn--primary" onclick={on_save} disabled={*busy}>{ i18n.t("common.save") }</button>
        </>
    };

    html! {
        <Modal {title} icon={Some(AttrValue::from(icon))} size={ModalSize::Sm} {on_close} footer={Some(footer)} class="ln-editor"
            subtitle={Some(AttrValue::from(i18n.t("notes.private")))}>
            <label class="pm-field">
                <span class="pm-label">{ if timed { i18n.t("notes.text_optional") } else { i18n.t("notes.text") } }</span>
                <textarea class="pm-input" rows="4" maxlength="10000" value={(*text).clone()} {oninput} />
            </label>
            if timed {
                <div class="ln-times">
                    { time_input(i18n.t("notes.start"), &start_field, "0:00".to_string()) }
                    { time_input(i18n.t("notes.end"), &end_field, i18n.t("notes.end_hint")) }
                </div>
            }
            if let Some(problem) = &*problem {
                <p class="pm-error" role="alert">{ problem.clone() }</p>
            }
        </Modal>
    }
}

#[derive(Properties, PartialEq)]
pub struct NoteRowProps {
    pub note: Note,
}

/// One note: its time (a button that plays from there), words, transcript and actions.
#[function_component(NoteRow)]
pub fn note_row(props: &NoteRowProps) -> Html {
    let (i18n, _) = use_translation();
    let confirming = use_state(|| false);
    let cutting = use_state(|| false);
    let note = &props.note;
    let is_highlight = note.end.is_some();
    let clips = use_selector(|s: &NotesState| s.clips);
    let icon = match (note.start, note.end) {
        _ if note.title.is_some() => "ph-scissors",
        (Some(_), Some(_)) => "ph-highlighter",
        (Some(_), None) => "ph-flag",
        _ => "ph-note-pencil",
    };
    let whole = match note.item.as_str() {
        "podcast" => i18n.t("notes.whole_podcast"),
        "video" => i18n.t("notes.whole_video"),
        _ => i18n.t("notes.whole_episode"),
    };

    let on_play = {
        let note = note.clone();
        Callback::from(move |e: MouseEvent| {
            if let Some(start) = note.start {
                play_note(&note, start, e);
            }
        })
    };
    let on_edit = {
        let note = note.clone();
        Callback::from(move |_: MouseEvent| open_stored(note.clone()))
    };
    let ask_delete = {
        let confirming = confirming.clone();
        Callback::from(move |_: MouseEvent| confirming.set(true))
    };
    let on_delete = {
        let confirming = confirming.clone();
        let (note_id, target) = (note.note_id, note.target());
        Callback::from(move |_: ()| {
            confirming.set(false);
            let Some((server, api_key, _)) = creds() else { return };
            spawn_local(async move {
                match notes_req::call_delete_note(&server, &api_key, note_id).await {
                    Ok(()) => changed(target),
                    Err(e) => error(e.to_string()),
                }
            });
        })
    };
    let on_audio = {
        let cutting = cutting.clone();
        let note_id = note.note_id;
        let started = i18n.t("notes.cutting_audio");
        Callback::from(move |_: MouseEvent| {
            let Some((server, api_key, _)) = creds() else { return };
            cutting.set(true);
            toast_info(&Dispatch::<NotificationState>::global(), started.clone());
            let cutting = cutting.clone();
            spawn_local(async move {
                match notes_req::call_highlight_audio(&server, &api_key, note_id).await {
                    Ok((name, audio)) => save_bytes(name.as_deref().unwrap_or("highlight.mp3"), "audio/mpeg", &audio),
                    Err(e) => error(e.to_string()),
                }
                cutting.set(false);
            });
        })
    };
    // Sharing a highlight makes it a clip.
    let on_share = {
        let note = note.clone();
        Callback::from(move |_: MouseEvent| match note.title {
            Some(_) => crate::components::clips::share(note.clone()),
            None => crate::components::clips::from_highlight(note.clone()),
        })
    };
    let shared = note.share.as_ref().is_some_and(|s| s.is_live((js_sys::Date::now() / 1000.0) as i64));
    let share_label = i18n.t(if note.title.is_some() { "clips.share" } else { "clips.make_from_highlight" });
    let close_confirm = {
        let confirming = confirming.clone();
        Callback::from(move |_: ()| confirming.set(false))
    };

    html! {
        <li class={classes!("ln-row", is_highlight.then_some("is-highlight"))}>
            <i class={classes!("ph", icon, "ln-row-icon")} aria-hidden="true"></i>
            <div class="ln-row-body">
                if let Some(span) = span_text(note) {
                    if note.available {
                        <button type="button" class="ln-row-time" onclick={on_play} title={i18n.t("notes.play_from_here")}>
                            <i class="ph ph-play"></i>{ span }
                        </button>
                    } else {
                        <span class="ln-row-time">{ span }</span>
                    }
                } else {
                    <span class="ln-row-whole">{ whole }</span>
                }
                if let Some(title) = note.title.as_ref().filter(|t| Some(*t) != note.episode_title.as_ref()) {
                    <p class="ln-row-title">{ title.clone() }</p>
                }
                if !note.text.is_empty() {
                    <p class="ln-row-text">{ note.text.clone() }</p>
                }
                if let Some(words) = note.transcript.as_ref().filter(|w| !w.is_empty()) {
                    <blockquote class="ln-row-transcript">{ words.clone() }</blockquote>
                }
            </div>
            <div class="ln-row-actions">
                if *clips && is_highlight && (note.available || shared) {
                    <button type="button" class="ln-icon-btn" onclick={on_share} title={share_label.clone()} aria-label={share_label}>
                        <i class={classes!("ph", if note.title.is_some() { "ph-share-network" } else { "ph-scissors" })}></i>
                    </button>
                }
                if is_highlight && note.available {
                    <button type="button" class="ln-icon-btn" onclick={on_audio} disabled={*cutting}
                        title={i18n.t("notes.download_audio")} aria-label={i18n.t("notes.download_audio")}>
                        if *cutting {
                            <i class="ph ph-spinner animate-spin"></i>
                        } else {
                            <i class="ph ph-download-simple"></i>
                        }
                    </button>
                }
                <button type="button" class="ln-icon-btn" onclick={on_edit} title={i18n.t("common.edit")} aria-label={i18n.t("common.edit")}>
                    <i class="ph ph-pencil-simple"></i>
                </button>
                <button type="button" class="ln-icon-btn" onclick={ask_delete} title={i18n.t("common.delete")} aria-label={i18n.t("common.delete")}>
                    <i class="ph ph-trash"></i>
                </button>
            </div>
            if *confirming {
                <ConfirmModal
                    title={i18n.t("notes.delete_title")}
                    message={Some(AttrValue::from(i18n.t("notes.delete_message")))}
                    confirm_label={i18n.t("common.delete")}
                    icon={Some(AttrValue::from("ph-trash"))}
                    danger={true}
                    on_confirm={on_delete}
                    on_close={close_confirm}
                />
            }
        </li>
    }
}

#[derive(Properties, PartialEq)]
pub struct NotesSectionProps {
    pub target: NoteTarget,
    /// Without the box and hint, for pages where notes are an aside.
    #[prop_or_default]
    pub compact: bool,
    #[prop_or_default]
    pub class: Classes,
}

/// The user's notes on one episode, video or podcast, with buttons to add more.
#[function_component(NotesSection)]
pub fn notes_section(props: &NotesSectionProps) -> Html {
    let (i18n, _) = use_translation();
    let target = props.target;
    let notes = use_item_notes(Some(target));
    let playing_here = use_selector_with_deps(
        |s: &UIState, target| {
            s.currently_playing.as_ref().is_some_and(|c| NoteTarget::of_episode(c.episode_id, c.is_youtube) == *target)
        },
        target,
    );
    let Some(notes) = notes else { return html! {} };

    let add = Callback::from(move |_: MouseEvent| open_new(target, None, None));
    let mark = Callback::from(|_: MouseEvent| mark_now());
    let is_podcast = matches!(target, NoteTarget::Podcast(_));
    html! {
        <section class={classes!("ln-section", (!props.compact).then_some("ep-pane"), props.class.clone())}>
            <div class="ln-section-head">
                <h2 class="ln-section-title"><i class="ph ph-note-pencil"></i>{ i18n.t("notes.my_notes") }</h2>
                <div class="inbox-actions">
                    <Link<Route> to={Route::Notes} classes="ln-see-all">{ i18n.t("notes.see_all") }</Link<Route>>
                    if *playing_here {
                        <button type="button" class="inbox-tool" onclick={mark}>
                            <i class="ph ph-flag"></i>{ i18n.t("notes.mark_now") }
                        </button>
                    }
                    <button type="button" class="inbox-tool" onclick={add}>
                        <i class="ph ph-plus"></i>{ i18n.t("notes.add_note") }
                    </button>
                </div>
            </div>
            if !notes.is_empty() {
                <ul class="ln-list">
                    { for notes.iter().map(|note| html! { <NoteRow key={note.note_id} note={note.clone()} /> }) }
                </ul>
            } else if !props.compact {
                <p class="ln-hint">{ if is_podcast { i18n.t("notes.podcast_hint") } else { i18n.t("notes.episode_hint") } }</p>
            }
        </section>
    }
}
