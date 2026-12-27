//! Clips: highlights with a title that can be shared with a link. The player's button stores the
//! last few seconds at once and opens the editor; the share dialog holds the link and downloads.

use crate::components::audio::source_url;
use crate::components::context::{NotificationState, UIState};
use crate::components::gen_components::{FallbackImage, DEFAULT_EPISODE_ART};
use crate::components::gen_funcs::save_bytes;
use crate::components::hls;
use crate::components::i18n::use_translation;
use crate::components::labels::creds;
use crate::components::listening_notes::{changed, error, new_client_id, now_playing, open_new, parse_time, span_text, tenths, time_text, NotesState, podcast_name};
use crate::components::modal::{ConfirmModal, CopyField, Modal};
use crate::components::player_ui::{fmt_time, set_playing};
use crate::requests::notes_req::{self, ClipCaptions, Note, NoteTarget, TranscriptLine};
use crate::requests::notify::toast_info;
use crate::requests::pod_req::{call_get_episode_metadata, EpisodeRequest};
use gloo_timers::callback::Interval;
use gloo_timers::future::TimeoutFuture;
use std::cell::RefCell;
use wasm_bindgen_futures::spawn_local;
use web_sys::{HtmlAudioElement, HtmlInputElement, HtmlSelectElement};
use yew::prelude::*;
use yewdux::prelude::*;

/// The lengths on offer for a clip made from the player.
const LENGTHS: [u32; 4] = [15, 30, 60, 90];
const LENGTH_KEY: &str = "pinepods_clip_length";
const MIN_SECONDS: f64 = 1.0;
/// As the server has them.
const MAX_SECONDS: f64 = 600.0;
const MAX_VIDEO_SECONDS: f64 = 180.0;
/// How much of the episode the editor shows either side of the clip.
const MARGIN: f64 = 45.0;

#[derive(Default, Clone, PartialEq, Store)]
pub struct ClipsState {
    /// The clip in the editor, and whether the player's button just made it.
    editing: Option<(Note, bool)>,
    sharing: Option<Note>,
    /// What's being played on its own: a clip's id and where it is, in seconds of the episode.
    preview: Option<(i32, f64)>,
}

fn store() -> Dispatch<ClipsState> {
    Dispatch::<ClipsState>::global()
}

pub fn edit(note: Note, just_added: bool) {
    store().reduce_mut(|s| s.editing = Some((note, just_added)));
}

pub fn share(note: Note) {
    store().reduce_mut(|s| s.sharing = Some(note));
}

/// To the millisecond: a tenth would cut into the next line of a transcript.
fn millis(seconds: f64) -> f64 {
    (seconds * 1000.0).round() / 1000.0
}

/// The length the listener last picked.
fn usual_length() -> u32 {
    web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|s| s.get_item(LENGTH_KEY).ok().flatten())
        .and_then(|v| v.parse().ok())
        .filter(|v| LENGTHS.contains(v))
        .unwrap_or(30)
}

fn remember_length(seconds: u32) {
    if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = storage.set_item(LENGTH_KEY, &seconds.to_string());
    }
}

/// Make a clip of what was just heard, while the episode plays on.
fn clip_now(live: String) {
    let Some((target, position)) = now_playing() else { return };
    if hls::playing_live() {
        return error(live);
    }
    let length = usual_length() as f64;
    let end = tenths(position);
    // Right at the beginning there's nothing behind yet: take what comes.
    let (start, end) = if end < 5.0 { (0.0, length) } else { ((end - length).max(0.0), end) };
    create(target, start, end, true);
}

/// Store a clip and open it. When that fails its times stay, in the editor for a new highlight.
pub fn create(target: NoteTarget, start: f64, end: f64, just_added: bool) {
    let Some((server, api_key, _)) = creds() else { return };
    let client_id = new_client_id();
    spawn_local(async move {
        match notes_req::call_add_clip(&server, &api_key, &client_id, target, millis(start), millis(end), just_added).await {
            Ok(note) => {
                edit(note, just_added);
                changed(Some(target));
            }
            Err(e) => {
                error(e.to_string());
                open_new(target, Some(tenths(start)), Some(tenths(end)));
            }
        }
    });
}

pub fn from_highlight(note: Note) {
    let (Some(start), Some(end), Some((server, api_key, _))) = (note.start, note.end, creds()) else { return };
    spawn_local(async move {
        match notes_req::call_update_clip(&server, &api_key, &note, start, end, "").await {
            Ok(clip) => {
                changed(clip.target());
                edit(clip, false);
            }
            Err(e) => error(e.to_string()),
        }
    });
}

/// Playing one stretch by itself, apart from the player.
mod preview {
    use super::*;

    thread_local! {
        static PLAYING: RefCell<Option<Playing>> = const { RefCell::new(None) };
    }

    struct Playing {
        audio: HtmlAudioElement,
        _timer: Interval,
        /// The player was going and carries on afterwards.
        resume: bool,
    }

    /// The address of an episode's sound.
    async fn source(note: &Note) -> Result<String, String> {
        if let Some(current) = Dispatch::<UIState>::global().get().currently_playing.as_ref() {
            if note.target() == Some(NoteTarget::of_episode(current.episode_id, current.is_youtube)) {
                return Ok(current.src.clone());
            }
        }
        let (Some((server, api_key, user_id)), Some(episode_id)) = (creds(), note.episode_id) else { return Err(String::new()) };
        let request = EpisodeRequest { episode_id, user_id, person_episode: false, is_youtube: note.item == "video" };
        let episode = call_get_episode_metadata(&server, Some(api_key.clone()), &request).await.map_err(|e| e.to_string())?;
        Ok(source_url(&server, &api_key, user_id, &episode, false))
    }

    pub fn play(note: Note, from: f64, until: f64, failed: String) {
        stop();
        let id = note.note_id;
        store().reduce_mut(|s| s.preview = Some((id, from)));
        spawn_local(async move {
            let src = match source(&note).await {
                Ok(src) => src,
                Err(_) => {
                    stop();
                    return error(failed);
                }
            };
            // Stopped, or on to another one meanwhile.
            if store().get().preview != Some((id, from)) {
                return;
            }
            let Ok(audio) = HtmlAudioElement::new() else { return };
            hls::set_src(&audio, &src);
            audio.set_volume((Dispatch::<UIState>::global().get().effective_volume() / 100.0).clamp(0.0, 1.0));
            audio.set_current_time(from);
            let resume = Dispatch::<UIState>::global().get().audio_playing == Some(true);
            if resume {
                set_playing(false);
            }
            let timer = {
                let audio = audio.clone();
                let mut taken_over = !resume;
                Interval::new(80, move || {
                    let player_on = Dispatch::<UIState>::global().get().audio_playing == Some(true);
                    // The player's own pause takes a moment to be noted.
                    taken_over |= !player_on;
                    let at = audio.current_time();
                    if player_on && taken_over {
                        PLAYING.with(|p| p.borrow_mut().iter_mut().for_each(|p| p.resume = false));
                        gloo_timers::callback::Timeout::new(0, stop).forget();
                    } else if at >= until || audio.ended() {
                        gloo_timers::callback::Timeout::new(0, stop).forget();
                    } else if at >= from - 0.5 {
                        store().reduce_mut(|s| s.preview = Some((id, at)));
                    }
                })
            };
            let started = if hls::owns(&audio) { Ok(hls::play(&audio)) } else { audio.play() };
            PLAYING.with(|p| *p.borrow_mut() = Some(Playing { audio, _timer: timer, resume }));
            let played = match started {
                Ok(started) => wasm_bindgen_futures::JsFuture::from(started).await.is_ok(),
                Err(_) => false,
            };
            if !played && store().get().preview.is_some_and(|(now, _)| now == id) {
                stop();
                error(failed);
            }
        });
    }

    pub fn stop() {
        let playing = PLAYING.with(|p| p.borrow_mut().take());
        if store().get().preview.is_some() {
            store().reduce_mut(|s| s.preview = None);
        }
        if let Some(playing) = playing {
            let _ = playing.audio.pause();
            hls::set_src(&playing.audio, "");
            if playing.resume {
                set_playing(true);
            }
        }
    }
}

/// Where the preview of this clip is, while it plays.
#[hook]
fn use_preview(note_id: i32) -> Option<f64> {
    let at = use_selector_with_deps(|s: &ClipsState, id| s.preview.filter(|(playing, _)| playing == id).map(|(_, at)| at), note_id);
    *at
}

/// The player's button: a clip of the last seconds, without stopping playback.
#[function_component(ClipButton)]
pub fn clip_button() -> Html {
    let (i18n, _) = use_translation();
    let supported = use_selector(|s: &NotesState| s.clips);
    if !*supported {
        return html! {};
    }
    let live = i18n.t("clips.not_live");
    let onclick = Callback::from(move |e: MouseEvent| {
        e.stop_propagation();
        clip_now(live.clone());
    });
    let label = AttrValue::from(i18n.t("clips.clip_now"));
    html! {
        <button type="button" class="player-btn" {onclick} title={label.clone()} aria-label={label}>
            <i class="ph ph-scissors"></i>
        </button>
    }
}

/// The editor and the share dialog. Mounted once at the app root.
#[function_component(ClipOverlays)]
pub fn clip_overlays() -> Html {
    let editing = use_selector(|s: &ClipsState| s.editing.clone());
    let sharing = use_selector(|s: &ClipsState| s.sharing.clone());
    html! {
        <>
            if let Some((note, just_added)) = &*editing {
                <ClipEditor key={note.note_id} note={note.clone()} just_added={*just_added} />
            }
            if let Some(note) = &*sharing {
                <ClipShareDialog key={note.note_id} note={note.clone()} />
            }
        </>
    }
}

/// The stretch of the episode shown around a clip.
fn window_around(start: f64, end: f64) -> (f64, f64) {
    ((start - MARGIN).max(0.0).floor(), (end + MARGIN).ceil())
}

/// The clip after a line is pressed: it grows to a line outside, or its nearer end moves in.
pub fn with_line((start, end): (f64, f64), line: &TranscriptLine) -> (f64, f64) {
    if line.start < start {
        (line.start, end)
    } else if line.end > end || line.start - start >= end - line.end {
        (start, line.end)
    } else {
        (line.start, end)
    }
}

/// The clip after a new start is typed. One past its end moves the whole clip there.
pub fn with_start((start, end): (f64, f64), to: f64) -> (f64, f64) {
    if end - to >= MIN_SECONDS { (to, end) } else { (to, to + end - start) }
}

/// The clip after a new end is typed. One before its start moves the whole clip there.
pub fn with_end((start, end): (f64, f64), to: f64) -> (f64, f64) {
    if to - start >= MIN_SECONDS { (start, to) } else { ((to - (end - start)).max(0.0), to) }
}

/// `start` moved back to the beginning of the line being said then.
pub fn to_line_start(start: f64, lines: &[TranscriptLine]) -> f64 {
    lines.iter().find(|l| l.start <= start && start < l.end).map_or(start, |l| l.start)
}

#[derive(Properties, PartialEq)]
struct ClipProps {
    note: Note,
    #[prop_or_default]
    just_added: bool,
}

#[function_component(ClipEditor)]
fn clip_editor(props: &ClipProps) -> Html {
    let (i18n, _) = use_translation();
    let note = &props.note;
    let target = note.target();
    let from_episode = note.episode_title.clone().unwrap_or_default();
    let own_title = note.title.clone().filter(|t| *t != from_episode).unwrap_or_default();
    let span = use_state(|| (note.start.unwrap_or_default(), note.end.unwrap_or_default()));
    let window = use_state(|| window_around(span.0, span.1));
    let title = use_state(|| own_title);
    let lines = use_state(Vec::<TranscriptLine>::new);
    let length = use_state(usual_length);
    let problem = use_state(|| None::<String>);
    let busy = use_state(|| false);
    let deleting = use_state(|| false);
    let at = use_preview(note.note_id);
    let lines_ref = use_node_ref();
    let (start, end) = *span;

    {
        let lines = lines.clone();
        use_effect_with(*window, move |(from, to)| {
            let (from, to) = (*from, *to);
            if let (Some(target), Some((server, api_key, _))) = (target, creds()) {
                spawn_local(async move {
                    if let Ok(found) = notes_req::call_get_lines(&server, &api_key, target, from, to).await {
                        lines.set(found);
                    }
                });
            }
            || ()
        });
    }
    // The clip's first line in view when the lines arrive.
    {
        let lines_ref = lines_ref.clone();
        use_effect_with(lines.len(), move |_| {
            if let Some(list) = lines_ref.cast::<web_sys::HtmlElement>() {
                if let Ok(Some(first)) = list.query_selector(".is-in") {
                    use wasm_bindgen::JsCast;
                    let first: web_sys::HtmlElement = first.unchecked_into();
                    list.set_scroll_top((first.offset_top() - 8).into());
                }
            }
            || ()
        });
    }
    use_effect_with((), |_| preview::stop);

    let set_span = {
        let (span, window, problem) = (span.clone(), window.clone(), problem.clone());
        let too_long = i18n.t("clips.too_long").replace("{minutes}", &((MAX_SECONDS / 60.0) as i64).to_string());
        Callback::from(move |(start, end): (f64, f64)| {
            let (start, end) = (millis(start.max(0.0)), millis(end));
            if end - start < MIN_SECONDS {
                // Drawn again, so that the field or handle goes back to where the clip is.
                problem.set(None);
                return;
            }
            if end - start > MAX_SECONDS {
                problem.set(Some(too_long.clone()));
                return;
            }
            preview::stop();
            problem.set(None);
            if start < window.0 || end > window.1 {
                window.set(window_around(start, end));
            }
            span.set((start, end));
        })
    };

    let on_close = Callback::from(|_: ()| store().reduce_mut(|s| s.editing = None));
    let save = |then_share: bool| {
        let (span, title, busy, problem) = (span.clone(), title.clone(), busy.clone(), problem.clone());
        let note = note.clone();
        Callback::from(move |_: MouseEvent| {
            let Some((server, api_key, _)) = creds() else { return };
            let ((start, end), title, note) = (*span, title.trim().to_string(), note.clone());
            let (busy, problem) = (busy.clone(), problem.clone());
            busy.set(true);
            spawn_local(async move {
                match notes_req::call_update_clip(&server, &api_key, &note, start, end, &title).await {
                    Ok(saved) => {
                        store().reduce_mut(|s| {
                            s.editing = None;
                            s.sharing = then_share.then_some(saved);
                        });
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

    let toggle_preview = {
        let note = note.clone();
        let failed = i18n.t("clips.cant_play");
        Callback::from(move |_: MouseEvent| match at {
            Some(_) => preview::stop(),
            None => preview::play(note.clone(), start, end, failed.clone()),
        })
    };

    let slider = |label: String, value: f64, set: Callback<f64>| {
        let oninput = Callback::from(move |e: InputEvent| {
            if let Ok(value) = e.target_unchecked_into::<HtmlInputElement>().value().parse() {
                set.emit(value);
            }
        });
        html! {
            <input type="range" min={window.0.to_string()} max={window.1.to_string()} step="0.1"
                value={value.to_string()} aria-label={label} aria-valuetext={time_text(value)} {oninput} />
        }
    };
    let percent = |seconds: f64| ((seconds - window.0) / (window.1 - window.0) * 100.0).clamp(0.0, 100.0);

    let edge = |label: String, value: f64, set: Callback<f64>, typed: Callback<f64>| {
        let nudge = |by: f64| {
            let set = set.clone();
            Callback::from(move |_: MouseEvent| set.emit(value + by))
        };
        let onchange = {
            Callback::from(move |e: Event| {
                let input = e.target_unchecked_into::<HtmlInputElement>();
                match parse_time(&input.value()) {
                    Some(seconds) => typed.emit(seconds),
                    None => input.set_value(&time_text(value)),
                }
            })
        };
        let (earlier, later) = (i18n.t("clips.earlier"), i18n.t("clips.later"));
        html! {
            <div class="cl-edge">
                <span class="pm-label">{ label.clone() }</span>
                <span class="cl-edge-row">
                    <button type="button" class="ln-icon-btn" onclick={nudge(-1.0)} title={earlier.clone()} aria-label={format!("{label}: {earlier}")}><i class="ph ph-minus"></i></button>
                    <input class="pm-input" type="text" value={time_text(value)} aria-label={label.clone()} {onchange} />
                    <button type="button" class="ln-icon-btn" onclick={nudge(1.0)} title={later.clone()} aria-label={format!("{label}: {later}")}><i class="ph ph-plus"></i></button>
                </span>
            </div>
        }
    };
    let set_start = { let set_span = set_span.clone(); Callback::from(move |v: f64| set_span.emit((v, end))) };
    let set_end = { let set_span = set_span.clone(); Callback::from(move |v: f64| set_span.emit((start, v))) };

    let drag_start = set_start.reform(move |v: f64| v.min(end - MIN_SECONDS));
    let drag_end = set_end.reform(move |v: f64| v.max(start + MIN_SECONDS));
    let type_start = set_span.reform(move |v: f64| with_start((start, end), v));
    let type_end = set_span.reform(move |v: f64| with_end((start, end), v));

    let length_chip = |seconds: u32| {
        let (length, set_span, lines) = (length.clone(), set_span.clone(), lines.clone());
        let picked = *length == seconds;
        let onclick = Callback::from(move |_: MouseEvent| {
            length.set(seconds);
            remember_length(seconds);
            set_span.emit((to_line_start((end - seconds as f64).max(0.0), &lines), end));
        });
        html! {
            <button type="button" class={classes!("cl-chip", picked.then_some("is-on"))} aria-pressed={picked.to_string()} {onclick}>
                { i18n.t("clips.seconds").replace("{count}", &seconds.to_string()) }
            </button>
        }
    };

    let line_html = |line: &TranscriptLine| {
        let inside = line.end > start && line.start < end;
        let said = at.is_some_and(|at| line.start <= at && at < line.end);
        let (set_span, clip, picked) = (set_span.clone(), (start, end), line.clone());
        let onclick = Callback::from(move |_: MouseEvent| set_span.emit(with_line(clip, &picked)));
        html! {
            <button type="button" class={classes!("cl-line", inside.then_some("is-in"), said.then_some("is-said"))} aria-pressed={inside.to_string()} {onclick}>
                <span class="cl-line-time">{ fmt_time(line.start, false) }</span>
                <span>{ line.text.clone() }</span>
            </button>
        }
    };

    let ask_delete = { let deleting = deleting.clone(); Callback::from(move |_: MouseEvent| deleting.set(true)) };
    let keep = { let deleting = deleting.clone(); Callback::from(move |_: ()| deleting.set(false)) };
    let on_title = {
        let title = title.clone();
        Callback::from(move |e: InputEvent| title.set(e.target_unchecked_into::<HtmlInputElement>().value()))
    };
    let footer = html! {
        <>
            <button type="button" class="pm-btn pm-btn--danger ln-delete" onclick={ask_delete} disabled={*busy}>{ i18n.t("common.delete") }</button>
            <button type="button" class="pm-btn pm-btn--ghost" onclick={save(false)} disabled={*busy}>{ i18n.t("common.save") }</button>
            <button type="button" class="pm-btn pm-btn--primary" onclick={save(true)} disabled={*busy}><i class="ph ph-share-network"></i>{ i18n.t("clips.share") }</button>
        </>
    };
    let play_label = i18n.t(if at.is_some() { "clips.stop" } else { "clips.play" });
    html! {
        <Modal title={i18n.t(if props.just_added { "clips.added" } else { "clips.edit" })} icon={Some(AttrValue::from("ph-scissors"))}
            subtitle={Some(AttrValue::from(i18n.t(if note.share.is_some() { "clips.is_shared" } else { "clips.private" })))}
            {on_close} footer={Some(footer)} class="cl-editor">
            <label class="pm-field">
                <span class="pm-label">{ i18n.t("clips.title_label") }</span>
                <input class="pm-input" type="text" maxlength="200" value={(*title).clone()} placeholder={from_episode} oninput={on_title} />
            </label>
            if props.just_added {
                <div class="cl-chips" role="group" aria-label={i18n.t("clips.length")}>{ for LENGTHS.iter().map(|s| length_chip(*s)) }</div>
            }
            <div class="cl-strip-row">
                <button type="button" class="cl-play" onclick={toggle_preview} title={play_label.clone()} aria-label={play_label}>
                    <i class={classes!("ph", if at.is_some() { "ph-stop" } else { "ph-play" })}></i>
                </button>
                <div class="cl-strip" style={format!("--from:{:.3}%;--to:{:.3}%", percent(start), percent(end))}>
                    <span class="cl-strip-track"></span>
                    <span class="cl-strip-clip"></span>
                    if let Some(at) = at {
                        <span class="cl-strip-head" style={format!("left:{:.3}%", percent(at))}></span>
                    }
                    { slider(i18n.t("notes.start"), start, drag_start) }
                    { slider(i18n.t("notes.end"), end, drag_end) }
                </div>
                <span class="cl-length">{ time_text(tenths(end - start)) }</span>
            </div>
            <div class="cl-edges">
                { edge(i18n.t("notes.start"), start, set_start, type_start) }
                { edge(i18n.t("notes.end"), end, set_end, type_end) }
            </div>
            if !lines.is_empty() {
                <div class="pm-field">
                    <span class="pm-label">{ i18n.t("clips.pick_lines") }</span>
                    <div class="cl-lines" ref={lines_ref}>{ for lines.iter().map(line_html) }</div>
                </div>
            }
            if let Some(problem) = &*problem {
                <p class="pm-error" role="alert">{ problem.clone() }</p>
            }
            if *deleting {
                <DeleteClip note={note.clone()} on_close={keep} />
            }
        </Modal>
    }
}

#[derive(Properties, PartialEq)]
struct DeleteClipProps {
    note: Note,
    on_close: Callback<()>,
}

#[function_component(DeleteClip)]
fn delete_clip(props: &DeleteClipProps) -> Html {
    let (i18n, _) = use_translation();
    let busy = use_state(|| false);
    let on_confirm = {
        let (note, busy, on_close) = (props.note.clone(), busy.clone(), props.on_close.clone());
        Callback::from(move |_: ()| {
            let Some((server, api_key, _)) = creds() else { return };
            let (note_id, target) = (note.note_id, note.target());
            let (busy, on_close) = (busy.clone(), on_close.clone());
            busy.set(true);
            spawn_local(async move {
                match notes_req::call_delete_note(&server, &api_key, note_id).await {
                    Ok(()) => {
                        store().reduce_mut(|s| s.editing = None);
                        changed(target);
                    }
                    Err(e) => error(e.to_string()),
                }
                busy.set(false);
                on_close.emit(());
            });
        })
    };
    html! {
        <ConfirmModal
            title={i18n.t("clips.delete_title")}
            message={Some(AttrValue::from(i18n.t(if props.note.share.is_some() { "clips.delete_shared" } else { "notes.delete_message" })))}
            confirm_label={i18n.t("common.delete")}
            icon={Some(AttrValue::from("ph-trash"))}
            danger={true}
            busy={*busy}
            {on_confirm}
            on_close={props.on_close.clone()}
        />
    }
}

/// A date for a time in unix seconds, as the browser writes them.
pub fn date_text(seconds: i64) -> String {
    let date = js_sys::Date::new(&(seconds as f64 * 1000.0).into());
    date.to_locale_date_string("default", &js_sys::Object::new()).into()
}

pub fn now() -> i64 {
    (js_sys::Date::now() / 1000.0) as i64
}

#[function_component(ClipShareDialog)]
fn clip_share_dialog(props: &ClipProps) -> Html {
    let (i18n, _) = use_translation();
    let note = use_state(|| props.note.clone());
    // Days the link lasts; empty for no end.
    let days = use_state(|| Some(60i64));
    let confirmed = use_state(|| false);
    let busy = use_state(|| false);
    let problem = use_state(|| None::<String>);
    let cutting = use_state(|| false);
    let shape = use_state(|| "square");
    let captions = use_state(|| "none".to_string());
    let choices = use_state(ClipCaptions::default);
    // How far the video is, in percent, while it's being made.
    let rendering = use_state(|| None::<u8>);
    // Cleared when the dialog closes, which ends the waiting for a video.
    let open = use_mut_ref(|| true);

    {
        let (captions, choices, note_id) = (captions.clone(), choices.clone(), note.note_id);
        use_effect_with((), move |_| {
            if let Some((server, api_key, _)) = creds() {
                spawn_local(async move {
                    if let Ok(found) = notes_req::call_clip_captions(&server, &api_key, note_id).await {
                        choices.set(found);
                        if found.transcript {
                            captions.set("transcript".to_string());
                        }
                    }
                });
            }
        });
    }
    {
        let open = open.clone();
        use_effect_with((), move |_| move || *open.borrow_mut() = false);
    }

    let on_close = Callback::from(|_: ()| store().reduce_mut(|s| s.sharing = None));
    let stored = {
        let (note, busy, problem) = (note.clone(), busy.clone(), problem.clone());
        Callback::from(move |result: Result<Note, String>| {
            match result {
                Ok(new) => {
                    changed(new.target());
                    note.set(new);
                }
                Err(e) => problem.set(Some(e)),
            }
            busy.set(false);
        })
    };
    let on_create = {
        let (busy, problem, stored) = (busy.clone(), problem.clone(), stored.clone());
        let (note_id, days, allow_private) = (note.note_id, *days, *confirmed);
        Callback::from(move |_: MouseEvent| {
            let Some((server, api_key, _)) = creds() else { return };
            busy.set(true);
            problem.set(None);
            let stored = stored.clone();
            spawn_local(async move {
                let made = notes_req::call_share_clip(&server, &api_key, note_id, days, allow_private).await;
                stored.emit(made.map_err(|e| e.to_string()));
            });
        })
    };
    let on_remove = {
        let (busy, stored, note_id) = (busy.clone(), stored.clone(), note.note_id);
        Callback::from(move |_: MouseEvent| {
            let Some((server, api_key, _)) = creds() else { return };
            busy.set(true);
            let stored = stored.clone();
            spawn_local(async move {
                stored.emit(notes_req::call_unshare_clip(&server, &api_key, note_id).await.map_err(|e| e.to_string()));
            });
        })
    };
    let on_days = {
        let days = days.clone();
        Callback::from(move |e: Event| days.set(e.target_unchecked_into::<HtmlSelectElement>().value().parse().ok()))
    };
    let on_confirmed = {
        let confirmed = confirmed.clone();
        Callback::from(move |e: Event| confirmed.set(e.target_unchecked_into::<HtmlInputElement>().checked()))
    };

    let on_audio = {
        let (cutting, open, note_id) = (cutting.clone(), open.clone(), note.note_id);
        let started = i18n.t("notes.cutting_audio");
        Callback::from(move |_: MouseEvent| {
            let Some((server, api_key, _)) = creds() else { return };
            cutting.set(true);
            let (cutting, open, started) = (cutting.clone(), open.clone(), started.clone());
            spawn_local(async move {
                toast_info(&Dispatch::<NotificationState>::global(), started);
                match notes_req::call_highlight_audio(&server, &api_key, note_id).await {
                    Ok((name, audio)) => save_bytes(name.as_deref().unwrap_or("clip.mp3"), "audio/mpeg", &audio),
                    Err(e) => error(e.to_string()),
                }
                if *open.borrow() {
                    cutting.set(false);
                }
            });
        })
    };
    let on_video = {
        let (rendering, open, problem) = (rendering.clone(), open.clone(), problem.clone());
        let (note_id, shape, captions) = (note.note_id, *shape, (*captions).clone());
        let failed = i18n.t("clips.video_failed");
        Callback::from(move |_: MouseEvent| {
            let Some((server, api_key, _)) = creds() else { return };
            rendering.set(Some(0));
            problem.set(None);
            let (rendering, open, problem) = (rendering.clone(), open.clone(), problem.clone());
            let (captions, failed) = (captions.clone(), failed.clone());
            spawn_local(async move {
                let result = loop {
                    match notes_req::call_make_video(&server, &api_key, note_id, shape, &captions).await {
                        Ok(status) if status.status == "ready" => {
                            break notes_req::call_get_video(&server, &api_key, note_id, shape, &captions).await.map_err(|e| e.to_string());
                        }
                        Ok(status) if status.status == "rendering" => {
                            if !*open.borrow() {
                                return;
                            }
                            rendering.set(Some(status.progress));
                        }
                        Ok(_) => break Err(failed),
                        Err(e) => break Err(e.to_string()),
                    }
                    TimeoutFuture::new(1000).await;
                };
                match result {
                    Ok((name, video)) => save_bytes(name.as_deref().unwrap_or("clip.mp4"), "video/mp4", &video),
                    Err(e) if *open.borrow() => problem.set(Some(e)),
                    Err(e) => error(e),
                }
                if *open.borrow() {
                    rendering.set(None);
                }
            });
        })
    };
    let on_captions = {
        let captions = captions.clone();
        Callback::from(move |e: Event| captions.set(e.target_unchecked_into::<HtmlSelectElement>().value()))
    };
    let shape_chip = |name: &'static str, label: String, icon: &'static str| {
        let (shape, picked) = (shape.clone(), *shape == name);
        let onclick = Callback::from(move |_: MouseEvent| shape.set(name));
        html! {
            <button type="button" class={classes!("cl-chip", picked.then_some("is-on"))} aria-pressed={picked.to_string()} disabled={rendering.is_some()} {onclick}>
                <i class={classes!("ph", icon)}></i>{ label }
            </button>
        }
    };

    let link = note.share.clone().filter(|s| s.is_live(now()));
    let seconds = note.end.unwrap_or_default() - note.start.unwrap_or_default();
    let server = creds().map(|c| c.0).unwrap_or_default();
    let lasts = |value: &'static str, label: String| {
        html! { <option {value} selected={days.map(|d| d.to_string()).unwrap_or_default() == value}>{ label }</option> }
    };
    let day_count = |n: &str| i18n.t("clips.days").replace("{count}", n);
    html! {
        <Modal title={i18n.t("clips.share")} icon={Some(AttrValue::from("ph-share-network"))} {on_close} class="cl-share"
            subtitle={note.title.clone().filter(|t| !t.is_empty()).map(AttrValue::from)}>
            if let Some(link) = link {
                <CopyField value={link.address(&server)} label={Some(AttrValue::from(i18n.t("clips.link")))} />
                <div class="cl-link-foot">
                    <span class="cl-hint">
                        { match link.expires_at {
                            Some(t) => i18n.t("clips.until").replace("{date}", &date_text(t)),
                            None => i18n.t("clips.no_end"),
                        } }
                    </span>
                    <button type="button" class="pm-btn pm-btn--ghost pm-btn--sm" onclick={on_remove} disabled={*busy}>
                        <i class="ph ph-link-break"></i>{ i18n.t("clips.remove_link") }
                    </button>
                </div>
            } else {
                <p class="pm-text">{ i18n.t("clips.link_explained") }</p>
                if note.private_feed {
                    <div class="cl-warning">
                        <label class="pm-check">
                            <input type="checkbox" checked={*confirmed} onchange={on_confirmed} />
                            <span>{ i18n.t("clips.private_feed") }<small>{ i18n.t("clips.private_feed_note") }</small></span>
                        </label>
                    </div>
                }
                <div class="cl-create">
                    <label class="pm-field">
                        <span class="pm-label">{ i18n.t("clips.lasts") }</span>
                        <select class="select pm-select-auto" onchange={on_days}>
                            { lasts("7", day_count("7")) }
                            { lasts("30", day_count("30")) }
                            { lasts("60", day_count("60")) }
                            { lasts("365", i18n.t("clips.a_year")) }
                            { lasts("", i18n.t("clips.no_end")) }
                        </select>
                    </label>
                    <button type="button" class="pm-btn pm-btn--primary" onclick={on_create} disabled={*busy || (note.private_feed && !*confirmed)}>
                        <i class="ph ph-link"></i>{ i18n.t("clips.create_link") }
                    </button>
                </div>
            }
            <div class="cl-downloads">
                <div class="cl-download">
                    <i class="ph ph-music-notes" aria-hidden="true"></i>
                    <span class="cl-download-name">{ i18n.t("clips.audio") }<small>{ "MP3" }</small></span>
                    <button type="button" class="pm-btn pm-btn--ghost pm-btn--sm" onclick={on_audio} disabled={*cutting}>
                        if *cutting { <span class="pm-spinner" aria-hidden="true"></span> }
                        { i18n.t("clips.download") }
                    </button>
                </div>
                <div class="cl-download">
                    <i class="ph ph-film-strip" aria-hidden="true"></i>
                    <span class="cl-download-name">{ i18n.t("clips.video") }<small>
                        if seconds > MAX_VIDEO_SECONDS {
                            { i18n.t("clips.video_limit").replace("{minutes}", &((MAX_VIDEO_SECONDS / 60.0) as i64).to_string()) }
                        } else {
                            { i18n.t("clips.video_note") }
                        }
                    </small></span>
                    if seconds <= MAX_VIDEO_SECONDS {
                        <button type="button" class="pm-btn pm-btn--ghost pm-btn--sm" onclick={on_video} disabled={rendering.is_some()}>
                            if let Some(done) = *rendering {
                                <span class="pm-spinner" aria-hidden="true"></span>{ format!("{done}%") }
                            } else {
                                { i18n.t("clips.download") }
                            }
                        </button>
                    }
                </div>
                if seconds <= MAX_VIDEO_SECONDS {
                    <div class="cl-video-options">
                        { shape_chip("square", i18n.t("clips.square"), "ph-square") }
                        { shape_chip("vertical", i18n.t("clips.vertical"), "ph-device-mobile") }
                        if choices.transcript || choices.uploaded {
                            <select class="select pm-select-auto" aria-label={i18n.t("clips.captions")} onchange={on_captions} disabled={rendering.is_some()}>
                                if choices.transcript {
                                    <option value="transcript" selected={*captions == "transcript"}>{ i18n.t("clips.captions") }</option>
                                }
                                if choices.uploaded {
                                    <option value="uploaded" selected={*captions == "uploaded"}>{ i18n.t("clips.captions_uploaded") }</option>
                                }
                                <option value="none" selected={*captions == "none"}>{ i18n.t("clips.captions_none") }</option>
                            </select>
                        }
                    </div>
                }
            </div>
            if let Some(problem) = &*problem {
                <p class="pm-error" role="alert">{ problem.clone() }</p>
            }
        </Modal>
    }
}

/// A clip in the list of all clips.
#[function_component(ClipRow)]
pub fn clip_row(props: &NoteOnly) -> Html {
    let (i18n, _) = use_translation();
    let note = &props.note;
    let deleting = use_state(|| false);
    let at = use_preview(note.note_id);
    // Leaving the page would leave nothing to stop it with.
    use_effect_with(note.note_id, |id| {
        let id = *id;
        move || {
            if store().get().preview.is_some_and(|(playing, _)| playing == id) {
                preview::stop();
            }
        }
    });
    let (start, end) = (note.start.unwrap_or_default(), note.end.unwrap_or_default());
    let toggle = {
        let note = note.clone();
        let failed = i18n.t("clips.cant_play");
        Callback::from(move |_: MouseEvent| match at {
            Some(_) => preview::stop(),
            None => preview::play(note.clone(), start, end, failed.clone()),
        })
    };
    let on_edit = { let note = note.clone(); Callback::from(move |_: MouseEvent| edit(note.clone(), false)) };
    let on_share = { let note = note.clone(); Callback::from(move |_: MouseEvent| share(note.clone())) };
    let ask_delete = { let deleting = deleting.clone(); Callback::from(move |_: MouseEvent| deleting.set(true)) };
    let keep = { let deleting = deleting.clone(); Callback::from(move |_: ()| deleting.set(false)) };
    let episode = note.episode_title.clone().unwrap_or_default();
    let title = note.title.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| episode.clone());
    let episode = Some(episode).filter(|e| !e.is_empty() && *e != title);
    let play_label = i18n.t(if at.is_some() { "clips.stop" } else { "clips.play" });
    let shared = note.share.as_ref().is_some_and(|s| s.is_live(now()));
    let done = at.map_or(0.0, |at| ((at - start) / (end - start).max(0.1) * 100.0).clamp(0.0, 100.0));
    html! {
        <li class="cl-row">
            <button type="button" class="cl-art" onclick={toggle} disabled={!note.available} title={play_label.clone()} aria-label={format!("{play_label}: {title}")}>
                <FallbackImage src={note.artwork.clone().unwrap_or_default()} fallback={DEFAULT_EPISODE_ART} alt="" class="cl-art-img" />
                if note.available {
                    <span class="cl-art-play"><i class={classes!("ph", if at.is_some() { "ph-stop" } else { "ph-play" })}></i></span>
                }
            </button>
            <div class="cl-row-body">
                <span class="cl-row-title">{ title }</span>
                <span class="cl-row-episode">
                    if let Some(episode) = episode { { episode }{ " · " } }
                    { podcast_name(note, "cl-row-podcast") }
                </span>
                <span class="cl-row-facts">
                    <span>{ span_text(note).unwrap_or_default() }</span>
                    if shared {
                        <span class="cl-shared"><i class="ph ph-link"></i>{ i18n.t("clips.shared") }</span>
                    }
                    if !note.available {
                        <span>{ i18n.t("notes.not_on_server") }</span>
                    }
                </span>
                if at.is_some() {
                    <span class="cl-row-progress"><span style={format!("width:{done:.2}%")}></span></span>
                }
            </div>
            <div class="ln-row-actions">
                // A link outlives the podcast, and has to be removable.
                if note.available || shared {
                    <button type="button" class="ln-icon-btn" onclick={on_share} title={i18n.t("clips.share")} aria-label={i18n.t("clips.share")}><i class="ph ph-share-network"></i></button>
                }
                if note.available {
                    <button type="button" class="ln-icon-btn" onclick={on_edit} title={i18n.t("common.edit")} aria-label={i18n.t("common.edit")}><i class="ph ph-pencil-simple"></i></button>
                }
                <button type="button" class="ln-icon-btn" onclick={ask_delete} title={i18n.t("common.delete")} aria-label={i18n.t("common.delete")}><i class="ph ph-trash"></i></button>
            </div>
            if *deleting {
                <DeleteClip note={note.clone()} on_close={keep} />
            }
        </li>
    }
}

#[derive(Properties, PartialEq)]
pub struct NoteOnly {
    pub note: Note,
}
