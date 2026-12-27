//! Searching transcripts by meaning: the switch, the embedding model, which podcasts, how far the
//! index is, and deleting it. Part of the AI settings, for admins.

use std::future::Future;

use gloo_timers::callback::Interval;
use yew::prelude::*;
use yewdux::prelude::*;

use crate::components::context::NotificationState;
use crate::components::i18n::use_translation;
use crate::components::modal::ConfirmModal;
use crate::components::setting_components::embedding_model::EmbeddingModelSettings;
use crate::pages::downloads::format_size;
use crate::requests::semantic_req::{call_delete_semantic_index, call_semantic_status, call_set_semantic, SemanticStatus};

/// How often to look while the index is being made.
const LOOK_EVERY_MS: u32 = 5_000;

#[function_component(SemanticSettings)]
pub fn semantic_settings() -> Html {
    let (i18n, _) = use_translation();
    // None where there's nothing to set: no admin, or an older server.
    let status = use_state(|| None::<SemanticStatus>);
    let busy = use_state(|| false);
    let turning_off = use_state(|| false);
    let delete_index = use_state(|| true);
    let limiting = use_state(|| false);

    let look = {
        let status = status.clone();
        move || {
            let status = status.clone();
            wasm_bindgen_futures::spawn_local(async move {
                if let Ok(now) = call_semantic_status().await {
                    status.set(Some(now));
                }
            });
        }
    };
    let changing = status.as_ref().is_some_and(|s| matches!(s.state.as_str(), "indexing" | "waiting"));
    use_effect_with(changing, move |changing| {
        look();
        let every = changing.then(|| Interval::new(LOOK_EVERY_MS, look));
        move || drop(every)
    });

    let Some(now) = (*status).clone() else { return html! {} };

    fn send(
        request: impl Future<Output = Result<SemanticStatus, String>> + 'static,
        busy: UseStateHandle<bool>,
        status: UseStateHandle<Option<SemanticStatus>>,
        failed: String,
    ) {
        busy.set(true);
        wasm_bindgen_futures::spawn_local(async move {
            match request.await {
                Ok(now) => status.set(Some(now)),
                Err(e) => {
                    Dispatch::<NotificationState>::global().reduce_mut(|s| s.error_message = Some(format!("{failed}: {e}")));
                }
            }
            busy.set(false);
        });
    }
    let failed = i18n.t("ai_settings.save_error");

    let on_toggle = {
        let (busy, status, turning_off, delete_index, failed) =
            (busy.clone(), status.clone(), turning_off.clone(), delete_index.clone(), failed.clone());
        let (enabled, has_index) = (now.enabled, now.indexed > 0);
        Callback::from(move |e: MouseEvent| {
            // The box shows what the server says.
            e.prevent_default();
            if enabled && has_index {
                delete_index.set(true);
                turning_off.set(true);
            } else {
                send(call_set_semantic(!enabled, false, None), busy.clone(), status.clone(), failed.clone());
            }
        })
    };
    let on_turn_off = {
        let (busy, status, turning_off, failed) = (busy.clone(), status.clone(), turning_off.clone(), failed.clone());
        let delete_index = *delete_index;
        Callback::from(move |_: ()| {
            turning_off.set(false);
            send(call_set_semantic(false, delete_index, None), busy.clone(), status.clone(), failed.clone());
        })
    };
    let choose = {
        let (busy, status, failed) = (busy.clone(), status.clone(), failed.clone());
        Callback::from(move |only: bool| send(call_set_semantic(true, false, Some(only)), busy.clone(), status.clone(), failed.clone()))
    };
    let on_which = {
        let (choose, limiting) = (choose.clone(), limiting.clone());
        let has_index = now.indexed > 0;
        Callback::from(move |e: Event| {
            let select: web_sys::HtmlSelectElement = e.target_unchecked_into();
            let only = select.value() == "chosen";
            if only && has_index {
                // Until it's confirmed.
                select.set_value("all");
                limiting.set(true);
            } else {
                choose.emit(only);
            }
        })
    };
    let on_model_saved = {
        let status = status.clone();
        Callback::from(move |now: SemanticStatus| status.set(Some(now)))
    };
    let on_delete = {
        let (busy, status) = (busy.clone(), status.clone());
        Callback::from(move |_: MouseEvent| send(call_delete_semantic_index(), busy.clone(), status.clone(), failed.clone()))
    };

    let size = format_size(now.bytes);
    let (text, share) = match now.state.as_str() {
        "indexing" => {
            let text = match now.problem.as_deref() {
                Some("unreachable") => i18n.t("semantic.stuck_unreachable"),
                Some("refused") => i18n.t("semantic.stuck_refused"),
                Some(_) => i18n.t("semantic.stuck_failed"),
                None => i18n.t("semantic.indexing"),
            };
            (text, Some(100.0 * now.indexed as f64 / now.transcripts.max(1) as f64))
        }
        "waiting" => (i18n.t("semantic.waiting"), None),
        "off" => (i18n.t("semantic.kept"), None),
        _ if now.chosen_only && now.chosen_podcasts == 0 => (i18n.t("semantic.none_chosen"), None),
        _ => (i18n.t("semantic.ready"), None),
    };
    let text = text
        .replace("{done}", &now.indexed.min(now.transcripts).to_string())
        .replace("{total}", &now.transcripts.to_string())
        .replace("{size}", &size);

    html! {
        <>
            <div class="settings-row">
                <div>
                    <div class="settings-row-label">{ i18n.t("semantic.enable") }</div>
                    <div class="settings-row-desc">{ i18n.t("semantic.enable_desc") }</div>
                    if !now.supported && !now.enabled {
                        <div class="settings-row-desc">{ i18n.t("semantic.needs_container") }</div>
                    }
                </div>
                <div class="settings-row-control">
                    <label class="toggle">
                        <input type="checkbox" class="semantic-switch" aria-label={i18n.t("semantic.enable")} checked={now.enabled}
                            disabled={*busy || (!now.supported && !now.enabled)} onclick={on_toggle} />
                        <span class="toggle-track"><span class="toggle-thumb"></span></span>
                    </label>
                </div>
            </div>
            if let Some(model) = now.model.clone() {
                <EmbeddingModelSettings {model} has_index={now.indexed > 0} on_saved={on_model_saved} />
            }
            if now.enabled && now.model.is_some() {
                <div class="settings-row">
                    <div>
                        <div class="settings-row-label">{ i18n.t("semantic.which") }</div>
                        if now.chosen_only {
                            <div class="settings-row-desc">
                                { i18n.t("semantic.which_chosen_desc").replace("{count}", &now.chosen_podcasts.to_string()) }
                            </div>
                        }
                    </div>
                    <div class="settings-row-control">
                        <select class="select semantic-which" style="width:280px;max-width:60vw;" aria-label={i18n.t("semantic.which")}
                            disabled={*busy} onchange={on_which}>
                            <option value="all" selected={!now.chosen_only}>{ i18n.t("semantic.which_all") }</option>
                            <option value="chosen" selected={now.chosen_only}>{ i18n.t("semantic.which_chosen") }</option>
                        </select>
                    </div>
                </div>
            }
            if now.enabled || now.indexed > 0 {
                <div class="settings-row">
                    <div style="flex:1;min-width:0;">
                        <div class="settings-row-label">{ i18n.t("semantic.index") }</div>
                        <div class="settings-row-desc" role="status">{ text }</div>
                        if let Some(share) = share {
                            <div style="height:4px;border-radius:var(--radius-full);background:var(--unfilled-color);margin-top:6px;overflow:hidden;">
                                <div style={format!("height:100%;width:{share:.1}%;background:var(--accent-color);transition:width var(--dur-base);")}></div>
                            </div>
                        }
                    </div>
                    if !now.enabled {
                        <div class="settings-row-control">
                            <button class="btn btn-secondary" disabled={*busy} onclick={on_delete}>
                                <i class="ph ph-trash"></i>
                                <span>{ i18n.t("semantic.delete_index") }</span>
                            </button>
                        </div>
                    }
                </div>
            }
            if *limiting {
                <ConfirmModal
                    title={i18n.t("semantic.limit_title")}
                    message={Some(AttrValue::from(i18n.t("semantic.limit_message")))}
                    confirm_label={i18n.t("semantic.limit_confirm")}
                    on_confirm={{ let limiting = limiting.clone(); Callback::from(move |_: ()| { limiting.set(false); choose.emit(true); }) }}
                    on_close={{ let limiting = limiting.clone(); Callback::from(move |_: ()| limiting.set(false)) }}
                />
            }
            if *turning_off {
                <ConfirmModal
                    title={i18n.t("semantic.turn_off_title")}
                    message={Some(AttrValue::from(i18n.t("semantic.turn_off_message")))}
                    confirm_label={i18n.t("semantic.turn_off")}
                    on_confirm={on_turn_off}
                    on_close={{ let turning_off = turning_off.clone(); Callback::from(move |_: ()| turning_off.set(false)) }}
                >
                    <label class="flex items-center gap-2" style="margin-top:12px;">
                        <input type="checkbox" checked={*delete_index}
                            onchange={{ let delete_index = delete_index.clone(); Callback::from(move |_: Event| delete_index.set(!*delete_index)) }} />
                        <span>{ i18n.t("semantic.delete_too").replace("{size}", &size) }</span>
                    </label>
                </ConfirmModal>
            }
        </>
    }
}
