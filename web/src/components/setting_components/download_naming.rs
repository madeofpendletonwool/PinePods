//! Settings: what server downloads are called. A template with variables is tried on real
//! episodes while it's typed; existing downloads are only renamed on request.

use super::ui::{
    add_button, chip, cover, empty, field, heading, icon_button, item, loading, options, say, say_failed,
    use_account, Tone,
};
use crate::components::i18n::{use_translation, I18n};
use crate::components::modal::{Modal, ModalSize};
use crate::requests::pod_req::{call_get_podcasts, Podcast};
use crate::requests::setting_reqs::{
    call_get_download_naming, call_preview_download_naming, call_preview_download_renames, call_set_download_naming,
    call_set_podcast_download_naming, call_start_download_renames, DownloadNaming, NamingError, NamingPreview,
    PodcastNaming, RenamePreview,
};
use gloo_timers::callback::Timeout;
use std::cell::Cell;
use std::rc::Rc;
use wasm_bindgen_futures::spawn_local;
use web_sys::{HtmlInputElement, HtmlSelectElement};
use yew::prelude::*;

/// Things a variable can do, to click in like the variables themselves.
const EXAMPLES: [(&str, &str); 6] = [
    ("[S{season:02}E{episode:02} - ]", "optional"),
    ("{season|0}", "fallback"),
    ("{date:DD MMM YYYY}", "date"),
    ("{track:04}", "padding"),
    ("{title:truncate(60)}", "truncate"),
    ("{podcast:slug}", "slug"),
];

/// How long typing pauses before the preview follows.
const PREVIEW_AFTER_MS: u32 = 250;

fn error_text(i18n: &I18n, error: &NamingError) -> String {
    // A mistake this version has no words for comes in English.
    let key = format!("download_naming.error_{}", error.code);
    match error.code.as_str() {
        "empty" | "too_long" | "unclosed_variable" | "unclosed_section" | "stray_brace" | "stray_bracket"
        | "unknown_variable" | "missing_name" | "extension" | "unknown_option" | "date_format" | "bad_argument"
        | "bad_character" | "bad_escape" | "leading_dot" | "empty_folder" | "no_file_name" | "fixed_file_name"
        | "section_without_variable" | "too_deep" | "too_many_folders" => i18n.t(&key).replace("{text}", &error.text),
        _ => error.message.clone(),
    }
}

/// The template with the part an error is about marked.
fn marked(template: &str, error: &NamingError) -> Html {
    let chars: Vec<char> = template.chars().collect();
    let start = error.position.min(chars.len());
    let end = (start + error.length).min(chars.len());
    let text = |part: &[char]| part.iter().collect::<String>();
    html! {
        <code class="dn-marked">
            { text(&chars[..start]) }
            <mark class={(start == end).then_some("is-gap")}>{ text(&chars[start..end]) }</mark>
            { text(&chars[end..]) }
        </code>
    }
}

#[derive(Properties, PartialEq)]
struct EditorProps {
    naming: Rc<DownloadNaming>,
    label: String,
    value: String,
    /// Preview this podcast's episodes only.
    #[prop_or_default]
    podcast_id: Option<i32>,
    onchange: Callback<String>,
    /// Whether the template can be saved.
    onvalid: Callback<bool>,
}

#[function_component(TemplateEditor)]
fn template_editor(props: &EditorProps) -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let input = use_node_ref();
    // What was previewed, with its result.
    let preview = use_state(|| None::<(String, NamingPreview)>);
    {
        let (preview, onvalid) = (preview.clone(), props.onvalid.clone());
        use_effect_with((props.value.clone(), props.podcast_id, account), move |(template, podcast_id, account)| {
            onvalid.emit(false);
            let current = Rc::new(Cell::new(true));
            let still = current.clone();
            let (template, podcast_id) = (template.clone(), *podcast_id);
            let timer = account.clone().map(|(server, key, _)| {
                Timeout::new(PREVIEW_AFTER_MS, move || {
                    spawn_local(async move {
                        let found = call_preview_download_naming(&server, &key, &template, podcast_id).await;
                        if !still.get() {
                            return;
                        }
                        match found {
                            Ok(found) => {
                                onvalid.emit(found.error.is_none());
                                preview.set(Some((template, found)));
                            }
                            Err(e) => log::error!("Failed to preview the naming: {e}"),
                        }
                    });
                })
            });
            move || {
                current.set(false);
                drop(timer);
            }
        });
    }
    // At the cursor, or over what is selected.
    let insert = {
        let (input, onchange) = (input.clone(), props.onchange.clone());
        move |text: String| {
            let (input, onchange) = (input.clone(), onchange.clone());
            Callback::from(move |_: MouseEvent| {
                let Some(input) = input.cast::<HtmlInputElement>() else { return };
                let at = input.selection_start().ok().flatten().unwrap_or(u32::MAX);
                let _ = input.set_range_text(&text);
                let after = at.saturating_add(text.encode_utf16().count() as u32);
                let _ = input.focus();
                let _ = input.set_selection_range(after, after);
                onchange.emit(input.value());
            })
        }
    };
    // Clicking a chip keeps the cursor where it is.
    let keep_focus = Callback::from(|e: MouseEvent| e.prevent_default());
    let insert_chip = |text: String, about: String, shown: String| {
        html! {
            <button type="button" class="dn-chip" title={about.clone()} aria-label={format!("{shown}: {about}")}
                onmousedown={keep_focus.clone()} onclick={insert(text)}>{ shown }</button>
        }
    };
    let typed = props.onchange.reform(|e: InputEvent| e.target_unchecked_into::<HtmlInputElement>().value());
    let picked = {
        let (naming, onchange) = (props.naming.clone(), props.onchange.clone());
        Callback::from(move |e: Event| {
            let id = e.target_unchecked_into::<HtmlSelectElement>().value();
            if let Some(preset) = naming.presets.iter().find(|p| p.id == id) {
                onchange.emit(preset.template.clone());
            }
        })
    };
    let preset = props.naming.presets.iter().find(|p| p.template == props.value.trim()).map_or("custom", |p| p.id.as_str());
    let presets = props
        .naming
        .presets
        .iter()
        .map(|p| (p.id.as_str(), i18n.t(&format!("download_naming.preset_{}", p.id))))
        .chain((preset == "custom").then(|| ("custom", i18n.t("download_naming.preset_custom"))));
    let found = (*preview).as_ref();
    let error = found.and_then(|(template, p)| Some((template, p.error.as_ref()?)));

    html! {
        <div class="st-form">
            { field(i18n.t("download_naming.start_from"), None, None, html! {
                <select class="select" onchange={picked}>{ options(presets, preset) }</select>
            }) }
            { field(props.label.clone(), Some(i18n.t("download_naming.template_hint")), error.map(|(_, e)| error_text(&i18n, e)), html! {
                <input ref={input} class="input st-mono" type="text" spellcheck="false" autocapitalize="off" autocomplete="off"
                    maxlength="500" value={props.value.clone()} oninput={typed} />
            }) }
            if let Some((template, error)) = error {
                { marked(template, error) }
            }
            <div class="dn-chips" role="group" aria-label={i18n.t("download_naming.variables")}>
                { for props.naming.variables.iter().map(|v| {
                    insert_chip(format!("{{{}}}", v.name), i18n.t(&format!("download_naming.var_{}", v.name)), v.name.clone())
                }) }
            </div>
            <div class="dn-examples">
                { for EXAMPLES.iter().map(|(text, about)| {
                    let about = i18n.t(&format!("download_naming.example_{about}"));
                    html! { <div>{ insert_chip(text.to_string(), about.clone(), text.to_string()) }<span>{ about }</span></div> }
                }) }
            </div>
            if let Some((_, NamingPreview { error: None, warnings, samples })) = found {
                <div class="dn-preview" aria-live="polite">
                    <div class="pm-label">{ i18n.t("download_naming.preview") }</div>
                    if warnings.iter().any(|w| w == "same_names") {
                        <p class="dn-warning"><i class="ph ph-warning"></i>{ i18n.t("download_naming.warning_same_names") }</p>
                    }
                    { for samples.iter().map(|s| html! {
                        <div class="dn-sample">
                            { path(&s.path) }
                            <span>{ format!("{} · {}", i18n.t(&format!("download_naming.sample_{}", s.reason)), s.title) }</span>
                        </div>
                    }) }
                </div>
            }
        </div>
    }
}

/// A path with its folders set back. It can break after each.
fn path(path: &str) -> Html {
    let (folders, name) = path.rsplit_once('/').map_or(("", path), |(folders, name)| (folders, name));
    html! {
        <code class="dn-path">
            { for folders.split('/').filter(|f| !f.is_empty()).map(|f| html! { <><span>{ format!("{f}/") }</span><wbr /></> }) }
            { name }
        </code>
    }
}

#[function_component(DownloadNamingSection)]
pub fn download_naming_section() -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let naming = use_state(|| None::<Rc<DownloadNaming>>);
    let failed = use_state(|| false);
    let template = use_state(String::new);
    let valid = use_state(|| false);
    let saving = use_state(|| false);
    let renaming = use_state(|| false);
    // The podcast whose own naming is open; `Some(None)` to pick one.
    let editing = use_state(|| None::<Option<PodcastNaming>>);

    let show = {
        let naming = naming.clone();
        Callback::from(move |found: DownloadNaming| naming.set(Some(Rc::new(found))))
    };
    {
        let (show, template, failed) = (show.clone(), template.clone(), failed.clone());
        use_effect_with(account.clone(), move |account| {
            if let Some((server, key, _)) = account.clone() {
                spawn_local(async move {
                    match call_get_download_naming(&server, &key).await {
                        Ok(found) => {
                            template.set(found.template.clone());
                            show.emit(found);
                        }
                        Err(e) => {
                            log::error!("Failed to load the download naming: {e}");
                            failed.set(true);
                        }
                    }
                });
            }
        });
    }
    let Some(now) = (*naming).clone() else {
        return if *failed { empty("ph-warning-circle", i18n.t("download_naming.load_failed")) } else { loading() };
    };

    let changed = template.trim() != now.template;
    let save = {
        let (account, show, template, saving) = (account.clone(), show.clone(), template.clone(), saving.clone());
        let (saved, failed) = (i18n.t("download_naming.saved"), i18n.t("settings_ui.save_failed"));
        Callback::from(move |_: MouseEvent| {
            let Some((server, key, _)) = account.clone() else { return };
            let (show, template, saving, saved, failed) = (show.clone(), template.clone(), saving.clone(), saved.clone(), failed.clone());
            saving.set(true);
            spawn_local(async move {
                match call_set_download_naming(&server, &key, &template).await {
                    Ok(found) => {
                        template.set(found.template.clone());
                        show.emit(found);
                        say(saved);
                    }
                    Err(e) => say_failed(&failed, e),
                }
                saving.set(false);
            });
        })
    };
    let discard = {
        let (template, before) = (template.clone(), now.template.clone());
        Callback::from(move |_: MouseEvent| template.set(before.clone()))
    };
    let remove = {
        let (account, show, failed) = (account.clone(), show.clone(), i18n.t("settings_ui.save_failed"));
        move |feed_id: i32| {
            let (account, show, failed) = (account.clone(), show.clone(), failed.clone());
            Callback::from(move |_: MouseEvent| {
                let Some((server, key, _)) = account.clone() else { return };
                let (show, failed) = (show.clone(), failed.clone());
                spawn_local(async move {
                    match call_set_podcast_download_naming(&server, &key, Some(feed_id), None, None).await {
                        Ok(found) => show.emit(found),
                        Err(e) => say_failed(&failed, e),
                    }
                });
            })
        }
    };
    let open = |podcast: Option<PodcastNaming>| {
        let editing = editing.clone();
        Callback::from(move |_: MouseEvent| editing.set(Some(podcast.clone())))
    };
    let start_rename = { let renaming = renaming.clone(); Callback::from(move |_: MouseEvent| renaming.set(true)) };

    html! {
        <>
            <TemplateEditor naming={now.clone()} label={i18n.t("download_naming.template")} value={(*template).clone()}
                onchange={let template = template.clone(); Callback::from(move |t| template.set(t))}
                onvalid={let valid = valid.clone(); Callback::from(move |v| valid.set(v))} />
            if changed || *saving {
                <div class="st-savebar">
                    <span>{ i18n.t("settings_ui.unsaved") }</span>
                    <button type="button" class="pm-btn pm-btn--sm pm-btn--ghost" onclick={discard} disabled={*saving}>
                        { i18n.t("settings_ui.discard") }
                    </button>
                    <button type="button" class="pm-btn pm-btn--sm pm-btn--primary" onclick={save} disabled={*saving || !*valid}>
                        if *saving { <span class="pm-spinner"></span> }
                        { i18n.t("settings.save_changes") }
                    </button>
                </div>
            }
            { heading(i18n.t("download_naming.rename_title"), Some(i18n.t("download_naming.rename_about")), html! {
                <button type="button" class="pm-btn pm-btn--sm" onclick={start_rename} disabled={changed}
                    title={changed.then(|| i18n.t("download_naming.save_first"))}>
                    { i18n.t("download_naming.rename_preview") }
                </button>
            }) }
            { heading(i18n.t("download_naming.podcasts_title"), Some(i18n.t("download_naming.podcasts_about")),
                add_button(i18n.t("download_naming.podcast_add"), open(None))) }
            <div class="st-list">
                { for now.podcasts.iter().map(|p| item(
                    cover(p.artwork.as_deref()),
                    html! { { p.podcast.clone() } },
                    html! { <code class="st-mono">{ p.template.clone() }</code> },
                    html! {
                        <>
                            { icon_button("ph-pencil-simple", i18n.t("download_naming.podcast_edit"), false, open(Some(p.clone()))) }
                            { icon_button("ph-trash", i18n.t("download_naming.podcast_remove"), false, remove(p.feed_id)) }
                        </>
                    },
                )) }
            </div>
            if let Some(podcast) = (*editing).clone() {
                <PodcastNamingModal naming={now} {podcast}
                    on_saved={let (editing, show) = (editing.clone(), show.clone()); Callback::from(move |found| { show.emit(found); editing.set(None); })}
                    on_close={let editing = editing.clone(); Callback::from(move |_: ()| editing.set(None))} />
            }
            if *renaming {
                <RenameModal on_close={let renaming = renaming.clone(); Callback::from(move |_: ()| renaming.set(false))} />
            }
        </>
    }
}

#[derive(Properties, PartialEq)]
struct PodcastNamingProps {
    naming: Rc<DownloadNaming>,
    /// None to pick one.
    podcast: Option<PodcastNaming>,
    on_saved: Callback<DownloadNaming>,
    on_close: Callback<()>,
}

#[function_component(PodcastNamingModal)]
fn podcast_naming_modal(props: &PodcastNamingProps) -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let podcasts = use_state(Vec::<Podcast>::new);
    let picked = use_state(|| None::<i32>);
    let template = use_state(|| props.podcast.as_ref().map_or_else(|| props.naming.template.clone(), |p| p.template.clone()));
    let valid = use_state(|| false);
    let saving = use_state(|| false);
    {
        let (podcasts, pick) = (podcasts.clone(), props.podcast.is_none());
        use_effect_with(account.clone(), move |account| {
            if let Some((server, key, user_id)) = account.clone().filter(|_| pick) {
                spawn_local(async move {
                    match call_get_podcasts(&server, &Some(key), &user_id).await {
                        Ok(mut found) => {
                            found.retain(|p| !p.feedurl.starts_with("local://"));
                            found.sort_by_key(|p| p.podcastname.to_lowercase());
                            podcasts.set(found);
                        }
                        Err(e) => log::error!("Failed to load the podcasts: {e}"),
                    }
                });
            }
        });
    }
    let feed_id = props.podcast.as_ref().map(|p| p.feed_id);
    let save = {
        let (template, saving, on_saved) = (template.clone(), saving.clone(), props.on_saved.clone());
        let (podcast_id, failed) = (*picked, i18n.t("settings_ui.save_failed"));
        Callback::from(move |_: MouseEvent| {
            let Some((server, key, _)) = account.clone() else { return };
            let (template, saving, on_saved, failed) = (template.clone(), saving.clone(), on_saved.clone(), failed.clone());
            saving.set(true);
            spawn_local(async move {
                match call_set_podcast_download_naming(&server, &key, feed_id, podcast_id, Some(template.as_str())).await {
                    Ok(found) => on_saved.emit(found),
                    Err(e) => {
                        saving.set(false);
                        say_failed(&failed, e);
                    }
                }
            });
        })
    };
    let chosen = feed_id.is_some() || picked.is_some();
    let footer = html! {
        <>
            <button type="button" class="pm-btn pm-btn--ghost" onclick={props.on_close.reform(|_: MouseEvent| ())}>{ i18n.t("common.cancel") }</button>
            <button type="button" class="pm-btn pm-btn--primary" disabled={*saving || !*valid || !chosen} onclick={save}>
                if *saving { <span class="pm-spinner"></span> }
                { i18n.t("settings.save_changes") }
            </button>
        </>
    };
    let onpick = {
        let picked = picked.clone();
        Callback::from(move |e: Event| picked.set(e.target_unchecked_into::<HtmlSelectElement>().value().parse().ok()))
    };
    html! {
        <Modal title={i18n.t("download_naming.podcast_title")} subtitle={props.podcast.as_ref().map(|p| AttrValue::from(p.podcast.clone()))}
            icon={Some(AttrValue::Static("ph-textbox"))} size={ModalSize::Lg} class="dn-dialog" on_close={props.on_close.clone()} footer={footer}>
            if props.podcast.is_none() {
                <div class="st-form">
                    { field(i18n.t("download_naming.podcast"), None, None, html! {
                        <select class="select" onchange={onpick}>
                            <option value="" selected={picked.is_none()} disabled=true>{ i18n.t("download_naming.podcast_pick") }</option>
                            { for podcasts.iter().map(|p| html! {
                                <option value={p.podcastid.to_string()} selected={*picked == Some(p.podcastid)}>{ p.podcastname.clone() }</option>
                            }) }
                        </select>
                    }) }
                </div>
            }
            <TemplateEditor naming={props.naming.clone()} label={i18n.t("download_naming.template")} value={(*template).clone()} podcast_id={*picked}
                onchange={let template = template.clone(); Callback::from(move |t| template.set(t))}
                onvalid={let valid = valid.clone(); Callback::from(move |v| valid.set(v))} />
        </Modal>
    }
}

#[derive(Properties, PartialEq)]
struct RenameProps {
    on_close: Callback<()>,
}

const RENAMES_PER_PAGE: usize = 100;

#[function_component(RenameModal)]
fn rename_modal(props: &RenameProps) -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let plan = use_state(|| None::<Result<RenamePreview, String>>);
    let busy = use_state(|| false);
    let load = {
        let (account, plan, busy) = (account.clone(), plan.clone(), busy.clone());
        // Adds the next page to what is shown.
        Callback::from(move |shown: Option<RenamePreview>| {
            let Some((server, key, _)) = account.clone() else { return };
            let (plan, busy) = (plan.clone(), busy.clone());
            busy.set(true);
            spawn_local(async move {
                let offset = shown.as_ref().map_or(0, |p| p.items.len());
                let found = call_preview_download_renames(&server, &key, offset, RENAMES_PER_PAGE).await;
                plan.set(Some(match (shown, found) {
                    (Some(shown), Ok(mut next)) if shown.token == next.token => {
                        next.items.splice(0..0, shown.items);
                        Ok(next)
                    }
                    (_, Ok(first)) if offset == 0 => Ok(first),
                    // The naming changed since the first page.
                    (_, Ok(_)) => call_preview_download_renames(&server, &key, 0, RENAMES_PER_PAGE).await.map_err(|e| e.to_string()),
                    (_, Err(e)) => Err(e.to_string()),
                }));
                busy.set(false);
            });
        })
    };
    {
        let load = load.clone();
        use_effect_with(account.clone(), move |_| load.emit(None));
    }
    let start = {
        let (account, busy, plan, on_close) = (account, busy.clone(), plan.clone(), props.on_close.clone());
        let (started, failed) = (i18n.t("download_naming.rename_started"), i18n.t("download_naming.rename_failed"));
        Callback::from(move |_: MouseEvent| {
            let (Some((server, key, _)), Some(Ok(shown))) = (account.clone(), (*plan).clone()) else { return };
            let (busy, on_close, started, failed) = (busy.clone(), on_close.clone(), started.clone(), failed.clone());
            busy.set(true);
            spawn_local(async move {
                match call_start_download_renames(&server, &key, &shown.token).await {
                    Ok(_) => {
                        say(started);
                        on_close.emit(());
                    }
                    Err(e) => {
                        busy.set(false);
                        say_failed(&failed, e);
                    }
                }
            });
        })
    };
    let body = match &*plan {
        None => loading(),
        Some(Err(e)) => empty("ph-warning-circle", e.clone()),
        Some(Ok(plan)) => {
            let count = |key: &str, n: usize| {
                (n > 0).then(|| html! { <li>{ i18n.t(&format!("download_naming.{key}")).replace("{n}", &n.to_string()) }</li> })
            };
            let listed = plan.renamed + plan.missing + plan.outside;
            html! {
                <>
                    if plan.renaming {
                        <p class="dn-warning"><i class="ph ph-warning"></i>{ i18n.t("download_naming.rename_running") }</p>
                    }
                    if listed == 0 {
                        { empty("ph-check-circle", i18n.t("download_naming.rename_nothing")) }
                    } else {
                        <ul class="dn-counts">
                            { for count("count_renamed", plan.renamed) }
                            { for count("count_unchanged", plan.unchanged) }
                            { for count("count_numbered", plan.numbered) }
                            { for count("count_missing", plan.missing) }
                            { for count("count_outside", plan.outside) }
                        </ul>
                        <p class="pm-hint">{ i18n.t("download_naming.rename_note") }</p>
                        <div class="dn-renames">
                            { for plan.items.iter().map(|i| {
                                let note = match i.outcome.as_str() {
                                    "missing" => Some(("note_missing", Tone::Bad)),
                                    "outside" => Some(("note_outside", Tone::Bad)),
                                    _ if i.shared => Some(("note_shared", Tone::Plain)),
                                    _ if i.numbered => Some(("note_numbered", Tone::Plain)),
                                    _ => None,
                                };
                                html! {
                                    <div class="dn-rename">
                                        <div class="dn-old">{ path(&i.from) }</div>
                                        if i.outcome == "rename" { <div><i class="ph ph-arrow-bend-down-right"></i>{ path(&i.to) }</div> }
                                        if let Some((key, tone)) = note { { chip(i18n.t(&format!("download_naming.{key}")), tone) } }
                                    </div>
                                }
                            }) }
                        </div>
                        if plan.items.len() < listed && !plan.items.is_empty() {
                            <button type="button" class="pm-btn pm-btn--sm dn-more" disabled={*busy}
                                onclick={let (load, plan) = (load.clone(), plan.clone()); Callback::from(move |_: MouseEvent| load.emit(Some(plan.clone())))}>
                                { i18n.t("download_naming.show_more") }
                            </button>
                        }
                    }
                </>
            }
        }
    };
    let renamed = matches!(&*plan, Some(Ok(p)) if !p.renaming).then(|| plan.as_ref().unwrap().as_ref().unwrap().renamed).unwrap_or(0);
    let footer = html! {
        <>
            <button type="button" class="pm-btn pm-btn--ghost" onclick={props.on_close.reform(|_: MouseEvent| ())}>{ i18n.t("common.cancel") }</button>
            <button type="button" class="pm-btn pm-btn--primary" disabled={*busy || renamed == 0} onclick={start}>
                if *busy { <span class="pm-spinner"></span> }
                { i18n.t("download_naming.rename_go").replace("{n}", &renamed.to_string()) }
            </button>
        </>
    };
    html! {
        <Modal title={i18n.t("download_naming.rename_title")} icon={Some(AttrValue::Static("ph-textbox"))} size={ModalSize::Lg}
            on_close={props.on_close.clone()} footer={footer}>
            { body }
        </Modal>
    }
}
