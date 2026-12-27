//! Which model makes the vectors for searching by meaning: the AI container's, or one of an
//! OpenAI-compatible server. All transcripts then go to that server, so that's always confirmed.

use yew::prelude::*;

use crate::components::i18n::use_translation;
use crate::components::modal::ConfirmModal;
use crate::requests::semantic_req::{call_set_semantic_model, EmbeddingModel, ModelChange, SemanticStatus};

#[derive(Properties, PartialEq)]
pub struct Props {
    pub model: EmbeddingModel,
    pub has_index: bool,
    pub on_saved: Callback<SemanticStatus>,
}

#[function_component(EmbeddingModelSettings)]
pub fn embedding_model_settings(props: &Props) -> Html {
    let (i18n, _) = use_translation();
    let stored = &props.model;
    let remote = use_state(|| stored.remote);
    let url = use_state(|| stored.url.clone().unwrap_or_default());
    let model = use_state(|| stored.model.clone().unwrap_or_default());
    let dimensions = use_state(|| stored.asked_dimensions.map(|n| n.to_string()).unwrap_or_default());
    let api_key = use_state(String::new);
    let clear_key = use_state(|| false);
    let asking = use_state(|| false);
    let busy = use_state(|| false);
    let error = use_state(|| None::<String>);

    let input = |handle: &UseStateHandle<String>| {
        let handle = handle.clone();
        Callback::from(move |e: InputEvent| handle.set(e.target_unchecked_into::<web_sys::HtmlInputElement>().value()))
    };
    let row = |label: &str, desc: Option<&str>, control: Html| {
        html! {
            <div class="settings-row">
                <div>
                    <div class="settings-row-label">{ i18n.t(label) }</div>
                    if let Some(desc) = desc { <div class="settings-row-desc">{ i18n.t(desc) }</div> }
                </div>
                <div class="settings-row-control">{ control }</div>
            </div>
        }
    };
    let text = |handle: &UseStateHandle<String>, label: &str, placeholder: &'static str| {
        html! {
            <input type="text" class="input" style="width:280px;max-width:60vw;" aria-label={i18n.t(label)}
                {placeholder} value={(**handle).clone()} oninput={input(handle)} />
        }
    };

    let on_where = {
        let (remote, error) = (remote.clone(), error.clone());
        Callback::from(move |e: Event| {
            error.set(None);
            remote.set(e.target_unchecked_into::<web_sys::HtmlSelectElement>().value() == "remote");
        })
    };
    let save = {
        let change = ModelChange {
            remote: *remote,
            url: Some((*url).clone()),
            model: Some((*model).clone()),
            api_key: Some(api_key.trim().to_string()).filter(|k| !k.is_empty()),
            clear_api_key: *clear_key,
            dimensions: dimensions.trim().parse().ok(),
            // Asked below.
            rebuild: true,
        };
        let (busy, asking, error, api_key, clear_key, on_saved) =
            (busy.clone(), asking.clone(), error.clone(), api_key.clone(), clear_key.clone(), props.on_saved.clone());
        Callback::from(move |_: ()| {
            let (busy, error, api_key, clear_key, on_saved, change) =
                (busy.clone(), error.clone(), api_key.clone(), clear_key.clone(), on_saved.clone(), change.clone());
            asking.set(false);
            busy.set(true);
            error.set(None);
            wasm_bindgen_futures::spawn_local(async move {
                match call_set_semantic_model(&change).await {
                    Ok(now) => {
                        api_key.set(String::new());
                        clear_key.set(false);
                        on_saved.emit(now);
                    }
                    Err(e) => error.set(Some(e)),
                }
                busy.set(false);
            });
        })
    };
    let on_save = {
        let (asking, save) = (asking.clone(), save.clone());
        let ask = *remote || props.has_index;
        Callback::from(move |_: MouseEvent| if ask { asking.set(true) } else { save.emit(()) })
    };
    let on_clear_key = {
        let (clear_key, api_key) = (clear_key.clone(), api_key.clone());
        Callback::from(move |_: MouseEvent| {
            api_key.set(String::new());
            clear_key.set(!*clear_key);
        })
    };

    let changed = *remote != stored.remote
        || *remote
            && (*url != stored.url.clone().unwrap_or_default()
                || *model != stored.model.clone().unwrap_or_default()
                || dimensions.trim().parse().ok() != stored.asked_dimensions
                || !api_key.trim().is_empty()
                || *clear_key);
    let complete = !*remote || !url.trim().is_empty() && !model.trim().is_empty();
    // Only another model needs a new index: not another key, or the same model somewhere else.
    let rebuilds = props.has_index
        && (*remote != stored.remote
            || *remote && (model.trim() != stored.model.clone().unwrap_or_default() || dimensions.trim().parse().ok() != stored.asked_dimensions));
    let key_placeholder = if *clear_key {
        i18n.t("ai_settings.api_key_will_clear")
    } else if stored.has_api_key {
        i18n.t("ai_settings.api_key_set")
    } else {
        String::new()
    };

    html! {
        <>
            { row("semantic.model_where", Some(if *remote { "semantic.model_remote_desc" } else { "semantic.model_container_desc" }), html! {
                <select class="select embedding-where" style="width:280px;max-width:60vw;" aria-label={i18n.t("semantic.model_where")} onchange={on_where}>
                    <option value="container" selected={!*remote}>{ i18n.t("semantic.model_container") }</option>
                    <option value="remote" selected={*remote}>{ i18n.t("ai_settings.asr_backend_openai") }</option>
                </select>
            }) }
            if *remote {
                <div class="settings-row">
                    <div class="settings-row-desc" role="note" style="display:flex;gap:8px;">
                        <i class="ph ph-warning" aria-hidden="true"></i>
                        <span>{ i18n.t("semantic.remote_notice") }</span>
                    </div>
                </div>
                { row("semantic.remote_url", Some("semantic.remote_url_desc"), text(&url, "semantic.remote_url", "https://api.example.com/v1")) }
                { row("semantic.remote_key", None, html! {
                    <>
                        <input type="password" class="input" style="width:280px;max-width:60vw;" aria-label={i18n.t("semantic.remote_key")}
                            autocomplete="off" placeholder={key_placeholder} disabled={*clear_key} value={(*api_key).clone()} oninput={input(&api_key)} />
                        if stored.has_api_key {
                            <button class="btn btn-secondary" onclick={on_clear_key}>
                                { i18n.t(if *clear_key { "ai_settings.keep_api_key" } else { "ai_settings.clear_api_key" }) }
                            </button>
                        }
                    </>
                }) }
                { row("semantic.remote_model", Some("semantic.remote_model_desc"), text(&model, "semantic.remote_model", "nomic-embed-text")) }
                { row("semantic.remote_dimensions", Some("semantic.remote_dimensions_desc"), text(&dimensions, "semantic.remote_dimensions", "")) }
            }
            if let Some(e) = (*error).clone() {
                <div class="settings-row"><div class="settings-row-desc" role="alert">{ e }</div></div>
            }
            if changed {
                <div class="settings-row">
                    <div class="settings-row-desc">{ if *remote { i18n.t("semantic.model_tried_first") } else { String::new() } }</div>
                    <div class="settings-row-control">
                        <button class="btn btn-primary embedding-save" disabled={*busy || !complete} onclick={on_save}>
                            { i18n.t(if *busy { "semantic.model_trying" } else { "semantic.model_save" }) }
                        </button>
                    </div>
                </div>
            }
            if *asking {
                <ConfirmModal
                    title={i18n.t(if *remote { "semantic.send_title" } else { "semantic.rebuild_title" })}
                    message={(*remote).then(|| AttrValue::from(i18n.t("semantic.send_message").replace("{server}", url.trim())))}
                    confirm_label={i18n.t(if *remote { "semantic.send_confirm" } else { "semantic.rebuild_confirm" })}
                    on_confirm={save}
                    on_close={{ let asking = asking.clone(); Callback::from(move |_: ()| asking.set(false)) }}
                >
                    if rebuilds { <p style="margin-top:12px;">{ i18n.t("semantic.rebuild_message") }</p> }
                </ConfirmModal>
            }
        </>
    }
}
