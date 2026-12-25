//! Every listening note the user has, searchable and grouped by the episode or podcast it's on.

use crate::components::app_drawer::App_drawer;
use crate::components::audio_player_bar::AudioPlayerBar;
use crate::components::clips::ClipRow;
use crate::components::context::NotificationState;
use crate::components::gen_components::{empty_message, FallbackImage, Search_nav, UseScrollToTop, DEFAULT_EPISODE_ART};
use crate::components::gen_funcs::save_bytes;
use crate::components::i18n::use_translation;
use crate::components::labels::{creds, use_signed_in};
use crate::components::listening_notes::{NoteRow, NotesState};
use crate::components::loading::Loading;
use crate::requests::notes_req::{self, Note, NotesPage};
use crate::requests::notify::toast_error;
use gloo_timers::callback::Timeout;
use std::rc::Rc;
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;
use yew_router::history::{BrowserHistory, History};
use yewdux::prelude::*;

const PAGE_SIZE: i64 = 100;

/// Neighbouring notes on the same thing. Without an id to go by (its episode has left the
/// server), the title and podcast tell.
pub fn group_notes(notes: &[Note]) -> Vec<Vec<Note>> {
    fn key(n: &Note) -> (&str, Option<i32>, Option<i32>, Option<&str>, Option<&str>) {
        (&n.item, n.episode_id, n.podcast_id, n.episode_title.as_deref(), n.podcast_name.as_deref())
    }
    let mut groups: Vec<Vec<Note>> = Vec::new();
    for note in notes {
        match groups.last_mut() {
            Some(group) if key(&group[0]) == key(note) => group.push(note.clone()),
            _ => groups.push(vec![note.clone()]),
        }
    }
    groups
}

/// The page a group's notes are about, while it's still on the server.
pub fn group_link(note: &Note) -> Option<String> {
    if !note.available {
        return None;
    }
    match (note.item.as_str(), note.episode_id, note.podcast_id) {
        ("video", Some(id), _) => Some(format!("/episode?episode_id={id}&youtube=true")),
        ("episode", Some(id), _) => Some(format!("/episode?episode_id={id}")),
        _ => None,
    }
}

#[function_component(Notes)]
pub fn notes() -> Html {
    let (i18n, _) = use_translation();
    let signed_in = use_signed_in();
    let changes = use_selector(|s: &NotesState| s.changes);
    let page = use_state(|| Rc::new(NotesPage::default()));
    let loading = use_state(|| true);
    let typed = use_state(String::new);
    let search = use_state(String::new);
    // Only clips, on their own tab.
    let clips = use_state(|| false);
    let exporting = use_state(|| false);
    // Answers to searches that have since changed are dropped.
    let latest = use_mut_ref(|| 0u32);

    {
        let search = search.clone();
        use_effect_with((*typed).clone(), move |typed| {
            let typed = typed.clone();
            let timer = Timeout::new(300, move || search.set(typed));
            move || drop(timer)
        });
    }

    let fetch = {
        let (page, loading, latest) = (page.clone(), loading.clone(), latest.clone());
        move |search: String, clips: bool, limit: i64, before: Option<Rc<NotesPage>>| {
            let Some((server, api_key, _)) = creds() else { return };
            let (page, loading, latest) = (page.clone(), loading.clone(), latest.clone());
            let ticket = {
                let mut n = latest.borrow_mut();
                *n += 1;
                *n
            };
            spawn_local(async move {
                let offset = before.as_ref().map_or(0, |p| p.notes.len() as i64);
                let result = notes_req::call_get_notes(&server, &api_key, &search, clips, limit, offset).await;
                if *latest.borrow() != ticket {
                    return;
                }
                match result {
                    Ok(mut next) => {
                        let clips = next.clips;
                        Dispatch::<NotesState>::global().reduce_mut(|s| s.clips = clips);
                        if let Some(before) = before {
                            next.notes = before.notes.iter().cloned().chain(next.notes).collect();
                        }
                        page.set(Rc::new(next));
                    }
                    Err(e) => toast_error(&Dispatch::<NotificationState>::global(), e.to_string()),
                }
                loading.set(false);
            });
        }
    };

    {
        let fetch = fetch.clone();
        // After an edit, as many as were showing.
        let shown = page.notes.len() as i64;
        use_effect_with(((*search).clone(), *clips, *changes, (*signed_in).clone()), move |(search, clips, _, _)| {
            fetch(search.clone(), *clips, shown.clamp(PAGE_SIZE, 500), None);
            || ()
        });
    }

    let on_search = {
        let typed = typed.clone();
        Callback::from(move |e: InputEvent| typed.set(e.target_unchecked_into::<web_sys::HtmlInputElement>().value()))
    };
    let load_more = {
        let (fetch, search, page, clips) = (fetch.clone(), search.clone(), page.clone(), *clips);
        Callback::from(move |_: MouseEvent| fetch((*search).clone(), clips, PAGE_SIZE, Some((*page).clone())))
    };
    let export = |format: &'static str, fallback: &'static str| {
        let exporting = exporting.clone();
        Callback::from(move |_: MouseEvent| {
            let Some((server, api_key, _)) = creds() else { return };
            exporting.set(true);
            let exporting = exporting.clone();
            spawn_local(async move {
                match notes_req::call_export_notes(&server, &api_key, format).await {
                    Ok((name, body)) => save_bytes(name.as_deref().unwrap_or(fallback), "application/octet-stream", &body),
                    Err(e) => toast_error(&Dispatch::<NotificationState>::global(), e.to_string()),
                }
                exporting.set(false);
            });
        })
    };

    let group_html = |group: &Vec<Note>| {
        let first = &group[0];
        let podcast = first.podcast_name.clone().unwrap_or_default();
        let (title, subtitle) = if first.item == "podcast" {
            (podcast, None)
        } else {
            (first.episode_title.clone().unwrap_or_default(), Some(podcast))
        };
        let title_html = match group_link(first) {
            Some(url) => {
                let onclick = Callback::from(move |e: MouseEvent| {
                    e.prevent_default();
                    BrowserHistory::new().push(url.clone());
                });
                html! { <button type="button" class="ln-group-title" {onclick}>{ title }</button> }
            }
            None => html! { <span class="ln-group-title">{ title }</span> },
        };
        html! {
            <section class="ln-group" key={first.note_id}>
                <header class="ln-group-head">
                    <FallbackImage src={first.artwork.clone().unwrap_or_default()} fallback={DEFAULT_EPISODE_ART} alt="" class="ln-group-art" />
                    <div class="ln-group-names">
                        { title_html }
                        if let Some(subtitle) = subtitle {
                            <span class="ln-group-podcast">{ subtitle }</span>
                        }
                        if !first.available {
                            <span class="ln-group-gone">{ i18n.t("notes.not_on_server") }</span>
                        }
                    </div>
                </header>
                <ul class="ln-list">
                    { for group.iter().map(|note| html! { <NoteRow key={note.note_id} note={note.clone()} /> }) }
                </ul>
            </section>
        }
    };

    let tab = |only_clips: bool, label: String, icon: &'static str| {
        let (clips, loading, page, on) = (clips.clone(), loading.clone(), page.clone(), *clips == only_clips);
        let onclick = Callback::from(move |_: MouseEvent| {
            if !on {
                loading.set(true);
                page.set(Rc::new(NotesPage { clips: page.clips, ..Default::default() }));
                clips.set(only_clips);
            }
        });
        html! {
            <button type="button" role="tab" class={classes!("cl-chip", on.then_some("is-on"))} aria-selected={on.to_string()} {onclick}>
                <i class={classes!("ph", icon)}></i>{ label }
            </button>
        }
    };

    let nothing = page.notes.is_empty();
    html! {
        <>
        <div class="main-container">
            <Search_nav />
            <UseScrollToTop />
            <div class="inbox-header">
                <div class="inbox-title-row">
                    <h1 class="inbox-title">
                        <i class="ph ph-note-pencil"></i>
                        { i18n.t("notes.title") }
                        if page.total > 0 {
                            <span class="inbox-count">{ page.total }</span>
                        }
                    </h1>
                    <div class="inbox-actions">
                        <button type="button" class="inbox-tool" disabled={*exporting || nothing} onclick={export("markdown", "listening-notes.md")}
                            title={i18n.t("notes.export_markdown")}>
                            <i class="ph ph-file-text"></i><span>{ i18n.t("notes.export_markdown") }</span>
                        </button>
                        <button type="button" class="inbox-tool" disabled={*exporting || nothing} onclick={export("json", "listening-notes.json")}
                            title={i18n.t("notes.export_json")}>
                            <i class="ph ph-file-code"></i><span>{ i18n.t("notes.export_json") }</span>
                        </button>
                    </div>
                </div>
                if page.clips {
                    <div class="cl-tabs" role="tablist">
                        { tab(false, i18n.t("clips.all_notes"), "ph-note-pencil") }
                        { tab(true, i18n.t("clips.clips"), "ph-scissors") }
                    </div>
                }
                <div class="ln-search">
                    <i class="ph ph-magnifying-glass"></i>
                    <input type="search" value={(*typed).clone()} oninput={on_search}
                        placeholder={i18n.t("notes.search")} aria-label={i18n.t("notes.search")} />
                </div>
            </div>
            if *loading {
                <Loading />
            } else if nothing {
                if search.is_empty() && *clips {
                    { empty_message(&i18n.t("clips.empty_title"), &i18n.t("clips.empty_message")) }
                } else if search.is_empty() {
                    { empty_message(&i18n.t("notes.empty_title"), &i18n.t("notes.empty_message")) }
                } else {
                    { empty_message(&i18n.t("notes.no_matches"), &i18n.t("notes.no_matches_message")) }
                }
            } else {
                if *clips {
                    <ul class="cl-list">
                        { for page.notes.iter().map(|note| html! { <ClipRow key={note.note_id} note={note.clone()} /> }) }
                    </ul>
                } else {
                    <div class="ln-groups">
                        { for group_notes(&page.notes).iter().map(group_html) }
                    </div>
                }
                if (page.notes.len() as i64) < page.total {
                    <div class="ln-more">
                        <button type="button" class="inbox-tool" onclick={load_more}>{ i18n.t("notes.load_more") }</button>
                    </div>
                }
            }
        </div>
        <App_drawer />
        <AudioPlayerBar />
        </>
    }
}
