//! The bar that acts on the podcasts ticked on the Podcasts page.

use std::collections::HashSet;

use yew::prelude::*;
use yewdux::prelude::*;

use crate::components::context::{AppState, FilterState, NotificationState, PodcastFeedState};
use crate::components::gen_funcs::format_error_message;
use crate::components::i18n::use_translation;
use crate::components::modal::{ConfirmModal, Modal, ModalSize};
use crate::requests::notify::{toast_error, toast_success};
use crate::requests::pod_req::PodcastExtra;
use crate::requests::podcast_bulk_req::{call_bulk_remove_podcasts, call_bulk_update_podcasts, PodcastChanges};

#[derive(Clone, PartialEq)]
enum Dialog {
    None,
    Category,
    Settings,
    Unsubscribe,
}

#[derive(Clone, PartialEq)]
enum Action {
    Change(PodcastChanges),
    Unsubscribe,
}

/// Show in the library what the server just changed.
fn apply_changes(pods: &mut [PodcastExtra], ids: &[i32], changes: &PodcastChanges) {
    for pod in pods.iter_mut().filter(|p| ids.contains(&p.podcastid)) {
        if let Some(on) = changes.favorite {
            pod.is_favorite = on;
        }
        if let Some(category) = &changes.add_category {
            let categories = pod.categories.get_or_insert_with(Default::default);
            if !categories.values().any(|c| c == category) {
                let next = categories.keys().filter_map(|k| k.parse::<i32>().ok()).max().unwrap_or(0) + 1;
                categories.insert(next.to_string(), category.clone());
            }
        }
    }
}

/// The settings the dialog offers: translation key, and where the answer goes.
const SETTINGS: [(&str, fn(&mut PodcastChanges) -> &mut Option<bool>); 5] = [
    ("auto_download", |c| &mut c.auto_download),
    ("auto_queue", |c| &mut c.auto_queue),
    ("auto_refresh", |c| &mut c.auto_refresh),
    ("inbox", |c| &mut c.inbox),
    ("notifications", |c| &mut c.notifications),
];

#[derive(Properties, PartialEq)]
pub struct PodcastBulkBarProps {
    pub selected: Vec<i32>,
    /// The podcasts the page lists now, for "select all".
    pub shown: Vec<i32>,
    pub on_select: Callback<HashSet<i32>>,
    pub on_done: Callback<()>,
}

#[function_component(PodcastBulkBar)]
pub fn podcast_bulk_bar(props: &PodcastBulkBarProps) -> Html {
    let (i18n, _) = use_translation();
    let server_downloads = crate::components::server_downloads::use_server_downloads();
    let auth = use_selector(|s: &AppState| s.auth_details.clone());
    let known_categories = use_selector(|s: &FilterState| s.category_filter_list.clone().unwrap_or_default());
    let dialog = use_state(|| Dialog::None);
    let category = use_state(String::new);
    let settings = use_state(PodcastChanges::default);
    let busy = use_state(|| false);
    let count = props.selected.len();
    let none = count == 0 || *busy;

    let run = {
        let credentials = auth.as_ref().as_ref().and_then(|a| Some((a.server_name.clone(), a.api_key.clone()?)));
        let (dialog, busy, category, settings) = (dialog.clone(), busy.clone(), category.clone(), settings.clone());
        let (selected, on_select) = (props.selected.clone(), props.on_select.clone());
        let changed_text = i18n.t("podcast_bulk.changed").to_string();
        let removed_text = i18n.t("podcast_bulk.removed").to_string();
        Callback::from(move |action: Action| {
            let Some((server, key)) = credentials.clone() else { return };
            let (dialog, busy, category, settings) = (dialog.clone(), busy.clone(), category.clone(), settings.clone());
            let (selected, on_select) = (selected.clone(), on_select.clone());
            let text = if action == Action::Unsubscribe { removed_text.clone() } else { changed_text.clone() };
            busy.set(true);
            wasm_bindgen_futures::spawn_local(async move {
                let result = match &action {
                    Action::Change(changes) => call_bulk_update_podcasts(&server, &key, &selected, changes).await,
                    Action::Unsubscribe => call_bulk_remove_podcasts(&server, &key, &selected).await,
                };
                let notify = Dispatch::<NotificationState>::global();
                busy.set(false);
                match result {
                    Ok(ids) => {
                        if let Action::Change(PodcastChanges { add_category: Some(added), .. }) = &action {
                            let added = added.clone();
                            Dispatch::<FilterState>::global().reduce_mut(move |s| {
                                let list = s.category_filter_list.get_or_insert_with(Vec::new);
                                if !list.contains(&added) {
                                    list.push(added);
                                }
                            });
                        }
                        toast_success(&notify, text.replace("{count}", &ids.len().to_string()));
                        Dispatch::<PodcastFeedState>::global().reduce_mut(move |s| {
                            let Some(pods) = s.podcast_feed_return_extra.as_mut().and_then(|r| r.pods.as_mut()) else { return };
                            match &action {
                                Action::Change(changes) => apply_changes(pods, &ids, changes),
                                Action::Unsubscribe => pods.retain(|p| !ids.contains(&p.podcastid)),
                            }
                        });
                        dialog.set(Dialog::None);
                        category.set(String::new());
                        settings.set(PodcastChanges::default());
                        on_select.emit(HashSet::new());
                    }
                    Err(e) => toast_error(&notify, format_error_message(&e.to_string())),
                }
            });
        })
    };
    let open = |d: Dialog| {
        let dialog = dialog.clone();
        Callback::from(move |_: MouseEvent| dialog.set(d.clone()))
    };
    let close = {
        let dialog = dialog.clone();
        Callback::from(move |_: ()| dialog.set(Dialog::None))
    };
    let favorite = |on: bool| {
        run.reform(move |_: MouseEvent| Action::Change(PodcastChanges { favorite: Some(on), ..Default::default() }))
    };
    let all_selected = !props.shown.is_empty() && props.shown.iter().all(|id| props.selected.contains(id));
    let toggle_all = {
        let shown = props.shown.clone();
        props.on_select.reform(move |_: MouseEvent| if all_selected { HashSet::new() } else { shown.iter().copied().collect() })
    };
    let title = i18n.t("podcast_bulk.selected").replace("{count}", &count.to_string());

    let open_dialog = match *dialog {
        Dialog::None => html! {},
        Dialog::Unsubscribe => html! {
            <ConfirmModal
                title={i18n.t("podcast_bulk.unsubscribe_title").replace("{count}", &count.to_string())}
                message={Some(AttrValue::from(i18n.t("podcast_bulk.unsubscribe_message")))}
                confirm_label={i18n.t("podcast_bulk.unsubscribe")}
                cancel_label={Some(AttrValue::from(i18n.t("podcast_bulk.cancel")))}
                icon={Some(AttrValue::Static("ph-trash"))}
                danger=true
                on_confirm={run.reform(|_: ()| Action::Unsubscribe)}
                on_close={close.clone()}
            />
        },
        Dialog::Category => {
            let name = category.trim().to_string();
            let oninput = {
                let category = category.clone();
                Callback::from(move |e: InputEvent| category.set(e.target_unchecked_into::<web_sys::HtmlInputElement>().value()))
            };
            let add = {
                let run = run.clone();
                let name = name.clone();
                Callback::from(move |_: ()| {
                    if !name.is_empty() {
                        run.emit(Action::Change(PodcastChanges { add_category: Some(name.clone()), ..Default::default() }));
                    }
                })
            };
            let onsubmit = add.reform(|e: SubmitEvent| e.prevent_default());
            html! {
                <Modal
                    title={i18n.t("podcast_bulk.add_category").to_string()}
                    subtitle={Some(AttrValue::from(title.clone()))}
                    icon={Some(AttrValue::Static("ph-tag"))}
                    size={ModalSize::Sm}
                    on_close={close.clone()}
                    dismissible={!*busy}
                    footer={Some(html! {
                        <button class="pm-btn pm-btn--primary" disabled={name.is_empty() || none} onclick={add.reform(|_: MouseEvent| ())}>
                            { i18n.t("podcast_bulk.add") }
                        </button>
                    })}
                >
                    <form class="pm-field" {onsubmit}>
                        <label class="pm-label" for="bulk-category">{ i18n.t("podcast_bulk.category_name") }</label>
                        <input id="bulk-category" class="input" type="text" maxlength="100" list="bulk-categories" value={(*category).clone()} {oninput} />
                        <datalist id="bulk-categories">
                            { for known_categories.iter().map(|c| html! { <option value={c.clone()} /> }) }
                        </datalist>
                    </form>
                </Modal>
            }
        }
        Dialog::Settings => {
            let rows = SETTINGS.iter().filter(|(name, _)| *name != "auto_download" || server_downloads).map(|(name, field)| {
                let mut current = (*settings).clone();
                let value = *field(&mut current);
                let onchange = {
                    let settings = settings.clone();
                    let field = *field;
                    Callback::from(move |e: Event| {
                        let mut next = (*settings).clone();
                        *field(&mut next) = match e.target_unchecked_into::<web_sys::HtmlSelectElement>().value().as_str() {
                            "on" => Some(true),
                            "off" => Some(false),
                            _ => None,
                        };
                        settings.set(next);
                    })
                };
                let label = i18n.t(&format!("podcast_bulk.setting_{name}"));
                html! {
                    <label class="pm-setting" key={*name}>
                        <span class="pm-setting-text"><span class="pm-setting-title">{ label }</span></span>
                        <select class="select pm-select-auto" {onchange}>
                            <option value="" selected={value.is_none()}>{ i18n.t("podcast_bulk.no_change") }</option>
                            <option value="on" selected={value == Some(true)}>{ i18n.t("podcast_bulk.on") }</option>
                            <option value="off" selected={value == Some(false)}>{ i18n.t("podcast_bulk.off") }</option>
                        </select>
                    </label>
                }
            });
            let changes = (*settings).clone();
            html! {
                <Modal
                    title={i18n.t("podcast_bulk.settings").to_string()}
                    subtitle={Some(AttrValue::from(title.clone()))}
                    icon={Some(AttrValue::Static("ph-sliders-horizontal"))}
                    on_close={close.clone()}
                    dismissible={!*busy}
                    footer={Some(html! {
                        <button
                            class="pm-btn pm-btn--primary"
                            disabled={none || changes == PodcastChanges::default()}
                            onclick={run.reform(move |_: MouseEvent| Action::Change(changes.clone()))}
                        >
                            { i18n.t("podcast_bulk.apply") }
                        </button>
                    })}
                >
                    <div class="pm-settings">{ for rows }</div>
                </Modal>
            }
        }
    };

    let button = |icon: &'static str, label: String, onclick: Callback<MouseEvent>| {
        html! {
            <button class="btn btn-secondary" disabled={none} {onclick}><i class={classes!("ph", icon)}></i>{ label }</button>
        }
    };
    html! {
        <>
            { open_dialog }
            <div class="bulk-actions-bar podcast-bulk-bar">
                <div class="bulk-actions-bar__count">
                    <i class="ph ph-check-circle"></i>{ &title }
                    <button class="bulk-select-button" onclick={toggle_all}>
                        { if all_selected { i18n.t("podcast_bulk.select_none") } else { i18n.t("podcast_bulk.select_all") } }
                    </button>
                </div>
                <div class="bulk-actions-bar__actions">
                    { button("ph-star", i18n.t("podcast_bulk.favorite"), favorite(true)) }
                    { button("ph-star", i18n.t("podcast_bulk.unfavorite"), favorite(false)) }
                    { button("ph-tag", i18n.t("podcast_bulk.add_category"), open(Dialog::Category)) }
                    { button("ph-sliders-horizontal", i18n.t("podcast_bulk.settings"), open(Dialog::Settings)) }
                    { button("ph-trash", i18n.t("podcast_bulk.unsubscribe"), open(Dialog::Unsubscribe)) }
                    <button class="btn btn-secondary" onclick={props.on_done.reform(|_: MouseEvent| ())}>
                        <i class="ph ph-x"></i>{ i18n.t("podcast_bulk.done") }
                    </button>
                </div>
            </div>
        </>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_bindgen_test::*;

    fn pod(id: i32, categories: serde_json::Value) -> PodcastExtra {
        serde_json::from_value(serde_json::json!({
            "podcastid": id, "podcastname": format!("Show {id}"), "feedurl": format!("https://example.com/{id}"),
            "artworkurl": null, "description": null, "episodecount": 3, "websiteurl": null, "categories": categories,
            "author": null, "explicit": false, "podcastindexid": 0, "play_count": 0, "episodes_played": 0,
            "oldest_episode_date": null, "is_youtube": false, "is_favorite": false,
        }))
        .unwrap()
    }

    #[wasm_bindgen_test]
    fn changes_show_on_the_ticked_podcasts_only() {
        let mut pods = vec![pod(1, serde_json::json!({ "1": "News" })), pod(2, serde_json::json!({ "4": "Comedy" })), pod(3, serde_json::json!({}))];
        let changes = PodcastChanges { favorite: Some(true), add_category: Some("News".into()), ..Default::default() };
        apply_changes(&mut pods, &[1, 2], &changes);
        assert_eq!(pods[0].categories.as_ref().unwrap().len(), 1, "already there");
        assert_eq!(pods[1].categories.as_ref().unwrap().get("5").map(String::as_str), Some("News"));
        assert!(pods[0].is_favorite && pods[1].is_favorite && !pods[2].is_favorite);
        assert!(pods[2].categories.as_ref().unwrap().is_empty());
    }
}
