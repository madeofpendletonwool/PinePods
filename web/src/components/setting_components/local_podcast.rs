//! Settings: make a podcast of a folder of audio files on the server.

use super::ui::{field, say, say_failed, switch_row, use_account, use_form, Form};
use crate::components::gen_components::ImagePicker;
use crate::components::i18n::use_translation;
use crate::components::modal::{label_text, Modal};
use crate::requests::setting_reqs::{
    call_add_local_podcast, call_add_local_podcast_artwork, call_detect_local_cover, call_list_local_directories,
    LocalDirEntry,
};
use wasm_bindgen_futures::spawn_local;
use web_sys::{File, FormData};
use yew::prelude::*;

/// Where the server keeps local media; paths are given relative to it.
const MEDIA_ROOT: &str = "/opt/pinepods/local-media/";

#[derive(Clone, PartialEq)]
struct Podcast {
    name: String,
    folder: String,
    author: String,
    description: String,
    explicit: bool,
    auto_refresh: bool,
}

impl Default for Podcast {
    fn default() -> Self {
        Podcast {
            name: String::new(),
            folder: String::new(),
            author: String::new(),
            description: String::new(),
            explicit: false,
            auto_refresh: true,
        }
    }
}

#[function_component(LocalPodcast)]
pub fn local_podcast() -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let form: Form<Podcast> = use_form();
    let artwork = use_state(|| None::<File>);
    // The cover found in the folder, used unless another is picked.
    let detected = use_state(|| None::<String>);
    let browsing = use_state(|| false);
    let busy = use_state(|| false);
    // Bumped after adding, to start over with an empty image picker.
    let version = use_state(|| 0u32);

    let detect = {
        let (account, detected) = (account.clone(), detected.clone());
        Callback::from(move |folder: String| {
            let Some((server, key, _)) = account.clone().filter(|_| !folder.trim().is_empty()) else {
                return detected.set(None);
            };
            let detected = detected.clone();
            spawn_local(async move {
                let found = call_detect_local_cover(&server, &key, folder.trim()).await.ok().flatten();
                detected.set(found.map(|path| format!("{server}{path}")));
            });
        })
    };
    let ready = !form.name.trim().is_empty() && !form.folder.trim().is_empty();
    let onsubmit = {
        let (form, artwork, detected) = (form.clone(), artwork.clone(), detected.clone());
        let (busy, version) = (busy.clone(), version.clone());
        let (added, failed) = (i18n.t("local_podcast.podcast_added"), i18n.t("local_podcast.failed_to_add"));
        let no_artwork = i18n.t("local_podcast.artwork_failed");
        Callback::from(move |e: SubmitEvent| {
            e.prevent_default();
            let Some((server, key, user_id)) = account.clone().filter(|_| ready && !*busy) else { return };
            let (podcast, file) = ((*form).clone(), (*artwork).clone());
            let (form, artwork, detected) = (form.clone(), artwork.clone(), detected.clone());
            let (busy, version) = (busy.clone(), version.clone());
            let (added, failed, no_artwork) = (added.clone(), failed.clone(), no_artwork.clone());
            busy.set(true);
            spawn_local(async move {
                let given = |text: &str| Some(text.trim().to_string()).filter(|t| !t.is_empty());
                let sent = call_add_local_podcast(
                    &server,
                    user_id,
                    podcast.folder.trim(),
                    podcast.name.trim(),
                    given(&podcast.description),
                    given(&podcast.author),
                    Some(podcast.explicit),
                    podcast.auto_refresh,
                    &key,
                );
                match sent.await {
                    Ok(made) => {
                        let mut artwork_sent = Ok(());
                        if let (Some(file), Ok(data)) = (file, FormData::new()) {
                            let _ = data.append_with_str("podcast_id", &made.podcastid.to_string());
                            let _ = data.append_with_str("user_id", &user_id.to_string());
                            let _ = data.append_with_blob_and_filename("artwork", &file, &file.name());
                            artwork_sent = call_add_local_podcast_artwork(&server, &key, data).await.map(|_| ());
                        }
                        match artwork_sent {
                            Ok(()) => say(added),
                            Err(e) => say_failed(&no_artwork, e),
                        }
                        form.load(Podcast::default());
                        artwork.set(None);
                        detected.set(None);
                        version.set(*version + 1);
                    }
                    Err(e) => say_failed(&failed, e),
                }
                busy.set(false);
            });
        })
    };
    let browse = |on: bool| {
        let browsing = browsing.clone();
        Callback::from(move |_: ()| browsing.set(on))
    };
    let on_folder = {
        let (form, detect, browsing) = (form.clone(), detect.clone(), browsing.clone());
        Callback::from(move |folder: String| {
            let chosen = folder.clone();
            form.edit(move |f| f.folder = chosen);
            detect.emit(folder);
            browsing.set(false);
        })
    };
    let on_blur = {
        let folder = form.folder.clone();
        detect.reform(move |_: FocusEvent| folder.clone())
    };
    let on_artwork = {
        let artwork = artwork.clone();
        Callback::from(move |file: Option<File>| artwork.set(file))
    };

    html! {
        <>
            if *browsing { <FolderDialog on_pick={on_folder} on_close={browse(false)} /> }
            <form id="local-podcast" class="st-form" {onsubmit}>
                <div class="pm-form-grid">
                    <div class="pm-span-2">
                        { field(i18n.t("local_podcast.folder"), Some(i18n.t("local_podcast.directory_path_help")), None, html! {
                            <span class="st-input-row">
                                <input type="text" class="input" autocapitalize="none" placeholder={i18n.t("local_podcast.directory_path_placeholder")}
                                    value={form.folder.clone()} oninput={form.typed(|f, v| f.folder = v)} onblur={on_blur} />
                                <button type="button" class="pm-btn" onclick={browse(true).reform(|_: MouseEvent| ())}>
                                    <i class="ph ph-folder-open"></i>{ i18n.t("local_podcast.browse") }
                                </button>
                            </span>
                        }) }
                    </div>
                    { field(i18n.t("local_podcast.podcast_name_placeholder"), None, None, html! {
                        <input type="text" class="input" value={form.name.clone()} oninput={form.typed(|f, v| f.name = v)} />
                    }) }
                    { field(i18n.t("local_podcast.author_placeholder"), None, None, html! {
                        <input type="text" class="input" value={form.author.clone()} oninput={form.typed(|f, v| f.author = v)} />
                    }) }
                    <div class="pm-span-2">
                        { field(i18n.t("local_podcast.description_placeholder"), None, None, html! {
                            <textarea class="input" rows="2" value={form.description.clone()} oninput={form.typed(|f, v| f.description = v)} />
                        }) }
                    </div>
                    <div class="pm-field pm-span-2">
                        <span class="pm-label">{ label_text(&i18n.t("local_podcast.artwork_label")) }</span>
                        <ImagePicker
                            key={format!("artwork-{}", *version)}
                            id={format!("local_podcast_artwork_{}", *version)}
                            on_change={on_artwork}
                            accept="image/jpeg,image/png,image/gif,image/webp"
                            supported_types={i18n.t("local_podcast.artwork_formats")}
                            default_preview={(*detected).clone()}
                            default_preview_label={i18n.t("local_podcast.artwork_detected")}
                        />
                    </div>
                </div>
            </form>
            { switch_row(i18n.t("local_podcast.auto_refresh_label"), Some(i18n.t("local_podcast.auto_refresh_help")), form.auto_refresh,
                *busy, form.set(|f, on| f.auto_refresh = on)) }
            { switch_row(i18n.t("local_podcast.explicit_label"), None, form.explicit, *busy, form.set(|f, on| f.explicit = on)) }
            <div class="st-form">
                <button type="submit" form="local-podcast" class="pm-btn pm-btn--primary st-submit" disabled={!ready || *busy}>
                    if *busy { <span class="pm-spinner"></span> } else { <i class="ph ph-plus"></i> }
                    { i18n.t("local_podcast.add_button") }
                </button>
            </div>
        </>
    }
}

#[derive(Properties, PartialEq)]
struct FolderDialogProps {
    on_pick: Callback<String>,
    on_close: Callback<()>,
}

/// Walks the folders of the server's local media.
#[function_component(FolderDialog)]
fn folder_dialog(props: &FolderDialogProps) -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let path = use_state(String::new);
    let folders = use_state(|| None::<Vec<LocalDirEntry>>);
    {
        let (folders, failed) = (folders.clone(), i18n.t("local_podcast.list_failed"));
        use_effect_with((account, (*path).clone()), move |(account, path)| {
            if let Some((server, key, _)) = account.clone() {
                let path = path.clone();
                folders.set(None);
                spawn_local(async move {
                    match call_list_local_directories(&server, &key, &path).await {
                        Ok(found) => folders.set(Some(found.directories)),
                        Err(e) => {
                            say_failed(&failed, e);
                            folders.set(Some(Vec::new()));
                        }
                    }
                });
            }
        });
    }
    let on_up = {
        let path = path.clone();
        Callback::from(move |_: MouseEvent| {
            path.set(path.rsplit_once('/').map(|(parent, _)| parent.to_string()).unwrap_or_default())
        })
    };
    let on_select = {
        let path = (*path).clone();
        props.on_pick.reform(move |_: MouseEvent| path.clone())
    };
    html! {
        <Modal title={i18n.t("local_podcast.select_a_folder")} subtitle={Some(AttrValue::from(format!("{MEDIA_ROOT}{}", *path)))}
            icon={Some(AttrValue::Static("ph-folder-open"))} on_close={props.on_close.clone()}
            footer={html! {
                <>
                    <button type="button" class="pm-btn pm-btn--ghost pm-foot-start" onclick={on_up} disabled={path.is_empty()}>
                        <i class="ph ph-arrow-up"></i>{ i18n.t("local_podcast.up") }
                    </button>
                    <button type="button" class="pm-btn pm-btn--ghost" onclick={props.on_close.reform(|_: MouseEvent| ())}>{ i18n.t("local_podcast.cancel") }</button>
                    <button type="button" class="pm-btn pm-btn--primary" onclick={on_select} disabled={path.is_empty()}>
                        <i class="ph ph-check"></i>{ i18n.t("local_podcast.select_this_folder") }
                    </button>
                </>
            }}>
            <div class="pm-list">
                { match &*folders {
                    None => html! { <div class="pm-list-empty"><span class="pm-spinner"></span></div> },
                    Some(found) if found.is_empty() => html! { <div class="pm-list-empty">{ i18n.t("local_podcast.no_subfolders") }</div> },
                    Some(found) => found.iter().map(|folder| {
                        let onclick = {
                            let (path, next) = (path.clone(), folder.path.clone());
                            Callback::from(move |_: MouseEvent| path.set(next.clone()))
                        };
                        html! {
                            <button type="button" class="pm-list-item" {onclick}>
                                <i class="ph ph-folder"></i>
                                <span class="pm-list-text">{ &folder.name }</span>
                                <span class="pm-list-meta">{ i18n.t("local_podcast.audio_files").replace("{count}", &folder.audio_count.to_string()) }</span>
                                <i class="ph ph-caret-right pm-list-caret"></i>
                            </button>
                        }
                    }).collect::<Html>(),
                } }
            </div>
        </Modal>
    }
}
