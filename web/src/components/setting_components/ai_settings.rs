// src/components/setting_components/ai_settings.rs
//
// AI settings (#726 transcription + #790 ad removal): shows whether the optional pinepods-ai
// sidecar is connected (per capability), lets an admin pick where transcription runs (the
// sidecar's whisper model or an OpenAI-compatible /audio/transcriptions server) and the LLM
// (local bundled GGUF or a remote OpenAI-compatible endpoint), pull new models, and shows a live
// queue of AI jobs (transcription, ad detection, model pulls).

use crate::components::context::{AppState, NotificationState};
use crate::requests::pod_req::{
    call_ai_pull_model, call_get_ai_models, call_get_ai_settings, call_get_ai_status_full,
    call_set_ai_auto_defaults, call_set_ai_enabled, call_update_ai_settings, AiModels, AiPullModelRequest,
    AiSettingsUpdate, AiStatus,
};
use crate::components::i18n::use_translation;
use web_sys::{HtmlInputElement, HtmlSelectElement};
use yew::prelude::*;
use crate::components::modal::Modal;
use crate::components::setting_components::semantic_settings::SemanticSettings;
use yewdux::prelude::*;

/// What an automatic switch is about.
#[derive(Clone, Copy, PartialEq)]
enum Auto {
    Transcribe,
    Ads,
    Chapters,
}

#[function_component(AiSettings)]
pub fn ai_settings() -> Html {
    let (i18n, _) = use_translation();
    let (state, _) = use_store::<AppState>();
    let (notif_state, _) = use_store::<NotificationState>();
    let server_name = state.auth_details.as_ref().map(|ud| ud.server_name.clone());
    let api_key = state.auth_details.as_ref().and_then(|ud| ud.api_key.clone());

    let ai_status = use_state(AiStatus::default);
    let checked = use_state(|| false);
    let is_admin = use_state(|| false); // could we load admin-only settings?
    let models = use_state(AiModels::default);

    // Editable form fields (populated from the loaded settings).
    let transcription_model = use_state(String::new);
    let llm_backend = use_state(|| "local".to_string());
    let llm_model = use_state(String::new);
    let llm_url = use_state(String::new);
    let llm_api_key = use_state(String::new);
    let has_api_key = use_state(|| false);
    let asr_backend = use_state(|| "sidecar".to_string());
    let asr_url = use_state(String::new);
    let asr_api_key = use_state(String::new);
    let has_asr_api_key = use_state(|| false);
    let clear_asr_api_key = use_state(|| false);
    let asr_model = use_state(String::new);
    let asr_language = use_state(String::new);
    let asr_chunk_seconds = use_state(|| "600".to_string());
    let asr_at_once = use_state(|| "1".to_string());
    let saving = use_state(|| false);
    let refresh = use_state(|| 0u32);

    // Pull-model form.
    let pull_kind = use_state(|| "gguf".to_string());
    let pull_model = use_state(String::new);
    let pull_repo = use_state(String::new);
    let pull_filename = use_state(String::new);

    // Job-queue modal open/close.
    let queue_open = use_state(|| false);

    {
        let ai_status = ai_status.clone();
        let checked = checked.clone();
        let is_admin = is_admin.clone();
        let models = models.clone();
        let transcription_model = transcription_model.clone();
        let llm_backend = llm_backend.clone();
        let llm_model = llm_model.clone();
        let llm_url = llm_url.clone();
        let has_api_key = has_api_key.clone();
        let asr_backend = asr_backend.clone();
        let asr_url = asr_url.clone();
        let has_asr_api_key = has_asr_api_key.clone();
        let asr_model = asr_model.clone();
        let asr_language = asr_language.clone();
        let asr_chunk_seconds = asr_chunk_seconds.clone();
        let asr_at_once = asr_at_once.clone();
        let server_name = server_name.clone();
        let api_key = api_key.clone();
        use_effect_with((api_key.clone(), *refresh), move |_| {
            if let Some(server_name) = server_name {
                wasm_bindgen_futures::spawn_local(async move {
                    if let Ok(st) = call_get_ai_status_full(&server_name, &api_key).await {
                        ai_status.set(st);
                    }
                    checked.set(true);
                    // Admin-only: settings + installed models.
                    if let Ok(s) = call_get_ai_settings(&server_name, &api_key).await {
                        transcription_model.set(s.transcription_model.clone());
                        llm_backend.set(s.llm_backend.clone());
                        llm_model.set(s.llm_model.clone().unwrap_or_default());
                        llm_url.set(s.llm_url.clone().unwrap_or_default());
                        has_api_key.set(s.has_api_key);
                        let backend = if s.transcription_backend == "openai" { "openai" } else { "sidecar" };
                        asr_backend.set(backend.to_string());
                        asr_url.set(s.transcription_url.clone().unwrap_or_default());
                        has_asr_api_key.set(s.has_transcription_api_key);
                        asr_model.set(s.transcription_remote_model.clone().unwrap_or_default());
                        asr_language.set(s.transcription_language.clone().unwrap_or_default());
                        asr_chunk_seconds.set(s.transcription_chunk_seconds.unwrap_or(600).to_string());
                        asr_at_once.set(s.transcription_at_once.unwrap_or(1).to_string());
                        is_admin.set(true);
                    }
                    let remote = None; // local + whisper listing; remote enumerated on demand
                    if let Ok(m) = call_get_ai_models(&server_name, &api_key, remote).await {
                        models.set(m);
                    }
                });
            }
            || ()
        });
    }

    let capability_row = |label: String, ready: bool| -> Html {
        let (color, text) = if ready {
            ("var(--success-color)", i18n.t("ai_settings.ready"))
        } else {
            ("var(--text-secondary-color)", i18n.t("ai_settings.not_configured"))
        };
        html! {
            <div class="settings-row">
                <div>
                    <div class="settings-row-label">{ label }</div>
                </div>
                <div class="settings-row-control">
                    <span style={format!("color:{};font-weight:500;", color)}>{ text }</span>
                </div>
            </div>
        }
    };

    // With transcription and ad detection both on external services, an absent AI container is fine.
    let sidecar_unneeded = ai_status.remote_transcription && ai_status.remote_ad_detection;
    let connection_badge = if ai_status.connected {
        html! { <span style="color:var(--success-color);font-weight:500;">{ i18n.t("ai_settings.connected") }</span> }
    } else if *checked && sidecar_unneeded {
        html! { <span style="color:var(--text-secondary-color);">{ i18n.t("ai_settings.not_needed") }</span> }
    } else if *checked {
        html! { <span style="color:var(--error-color);font-weight:500;">{ i18n.t("ai_settings.not_connected") }</span> }
    } else {
        html! { <span style="color:var(--text-secondary-color);">{ i18n.t("ai_settings.checking") }</span> }
    };

    // ---- input handlers ----
    let set_from_select = |handle: UseStateHandle<String>| {
        Callback::from(move |e: Event| {
            if let Some(sel) = e.target_dyn_into::<HtmlSelectElement>() {
                handle.set(sel.value());
            }
        })
    };
    let set_from_input = |handle: UseStateHandle<String>| {
        Callback::from(move |e: InputEvent| {
            if let Some(inp) = e.target_dyn_into::<HtmlInputElement>() {
                handle.set(inp.value());
            }
        })
    };

    let on_save = {
        let server_name = server_name.clone();
        let api_key = api_key.clone();
        let transcription_model = transcription_model.clone();
        let llm_backend = llm_backend.clone();
        let llm_model = llm_model.clone();
        let llm_url = llm_url.clone();
        let llm_api_key = llm_api_key.clone();
        let asr_backend = asr_backend.clone();
        let asr_url = asr_url.clone();
        let asr_api_key = asr_api_key.clone();
        let clear_asr_api_key = clear_asr_api_key.clone();
        let asr_model = asr_model.clone();
        let asr_language = asr_language.clone();
        let asr_chunk_seconds = asr_chunk_seconds.clone();
        let asr_at_once = asr_at_once.clone();
        let saving = saving.clone();
        let refresh = refresh.clone();
        let saved_msg = i18n.t("ai_settings.saved").to_string();
        let err_msg = i18n.t("ai_settings.save_error").to_string();
        Callback::from(move |_: MouseEvent| {
            let (server_name, api_key) = (server_name.clone(), api_key.clone());
            let update = AiSettingsUpdate {
                transcription_model: (*transcription_model).clone(),
                llm_backend: (*llm_backend).clone(),
                llm_model: Some((*llm_model).clone()).filter(|s| !s.is_empty()),
                llm_url: Some((*llm_url).clone()).filter(|s| !s.is_empty()),
                llm_api_key: Some((*llm_api_key).clone()).filter(|s| !s.is_empty()),
                clear_api_key: false,
                whisper_device: None,
                whisper_compute_type: None,
                transcription_backend: Some((*asr_backend).clone()),
                transcription_url: Some(asr_url.trim().to_string()),
                transcription_api_key: Some(asr_api_key.trim().to_string()).filter(|s| !s.is_empty()),
                clear_transcription_api_key: *clear_asr_api_key,
                transcription_remote_model: Some(asr_model.trim().to_string()),
                transcription_language: Some(asr_language.trim().to_string()),
                transcription_chunk_seconds: asr_chunk_seconds.trim().parse().ok(),
                transcription_at_once: asr_at_once.trim().parse().ok(),
            };
            let (saving, refresh) = (saving.clone(), refresh.clone());
            let (saved_msg, err_msg) = (saved_msg.clone(), err_msg.clone());
            let llm_api_key = llm_api_key.clone();
            let (asr_api_key, clear_asr_api_key) = (asr_api_key.clone(), clear_asr_api_key.clone());
            saving.set(true);
            if let Some(server_name) = server_name {
                wasm_bindgen_futures::spawn_local(async move {
                    match call_update_ai_settings(&server_name, &api_key, &update).await {
                        Ok(_) => {
                            llm_api_key.set(String::new());
                            asr_api_key.set(String::new());
                            clear_asr_api_key.set(false);
                            Dispatch::<NotificationState>::global().reduce_mut(|s| s.info_message = Some(saved_msg));
                            refresh.set(*refresh + 1);
                        }
                        Err(e) => Dispatch::<NotificationState>::global().reduce_mut(|s| s.error_message = Some(format!("{}: {}", err_msg, e))),
                    }
                    saving.set(false);
                });
            }
        })
    };

    let on_pull = {
        let server_name = server_name.clone();
        let api_key = api_key.clone();
        let pull_kind = pull_kind.clone();
        let pull_model = pull_model.clone();
        let pull_repo = pull_repo.clone();
        let pull_filename = pull_filename.clone();
        let llm_url = llm_url.clone();
        let started = i18n.t("ai_settings.pull_started").to_string();
        let err = i18n.t("ai_settings.pull_error").to_string();
        Callback::from(move |_: MouseEvent| {
            let (server_name, api_key) = (server_name.clone(), api_key.clone());
            let kind = (*pull_kind).clone();
            let request = AiPullModelRequest {
                kind: kind.clone(),
                model: pull_model.trim().to_string(),
                repo: Some(pull_repo.trim().to_string()).filter(|s| !s.is_empty()),
                filename: Some(pull_filename.trim().to_string()).filter(|s| !s.is_empty()),
                url: if kind == "ollama" { Some((*llm_url).clone()).filter(|s| !s.is_empty()) } else { None },
            };
            let (started, err) = (started.clone(), err.clone());
            if let Some(server_name) = server_name {
                wasm_bindgen_futures::spawn_local(async move {
                    match call_ai_pull_model(&server_name, &api_key, &request).await {
                        Ok(_) => Dispatch::<NotificationState>::global().reduce_mut(|s| s.info_message = Some(started)),
                        Err(e) => Dispatch::<NotificationState>::global().reduce_mut(|s| s.error_message = Some(format!("{}: {}", err, e))),
                    }
                });
            }
        })
    };

    let toggling = use_state(|| false);
    let on_toggle_enabled = {
        let server_name = server_name.clone();
        let api_key = api_key.clone();
        let ai_status = ai_status.clone();
        let toggling = toggling.clone();
        let refresh = refresh.clone();
        let err_msg = i18n.t("ai_settings.save_error").to_string();
        Callback::from(move |_: MouseEvent| {
            let Some(server_name) = server_name.clone() else { return };
            let api_key = api_key.clone();
            let enabled = !ai_status.enabled;
            let (toggling, refresh, err_msg) = (toggling.clone(), refresh.clone(), err_msg.clone());
            toggling.set(true);
            wasm_bindgen_futures::spawn_local(async move {
                if let Err(e) = call_set_ai_enabled(&server_name, &api_key, enabled).await {
                    Dispatch::<NotificationState>::global()
                        .reduce_mut(|s| s.error_message = Some(format!("{}: {}", err_msg, e)));
                }
                toggling.set(false);
                refresh.set(*refresh + 1);
            });
        })
    };

    let enabled_row = html! {
        <div class="settings-row">
            <div>
                <div class="settings-row-label">{ i18n.t("ai_settings.enable_ai") }</div>
                <div class="settings-row-desc">{ i18n.t("ai_settings.enable_ai_desc") }</div>
            </div>
            <div class="settings-row-control">
                <label class="toggle">
                    <input type="checkbox" checked={ai_status.enabled} disabled={*toggling || !*checked}
                        onclick={on_toggle_enabled} />
                    <span class="toggle-track"><span class="toggle-thumb"></span></span>
                </label>
            </div>
        </div>
    };

    // Server-wide auto switches, OR'd with each podcast's own opt-ins.
    let auto_row = |label: String, desc: String, on: bool, what: Auto| -> Html {
        let onclick = {
            let (server_name, api_key) = (server_name.clone(), api_key.clone());
            let (toggling, refresh) = (toggling.clone(), refresh.clone());
            let err_msg = i18n.t("ai_settings.save_error").to_string();
            Callback::from(move |_: MouseEvent| {
                let Some(server_name) = server_name.clone() else { return };
                let api_key = api_key.clone();
                let (toggling, refresh, err_msg) = (toggling.clone(), refresh.clone(), err_msg.clone());
                let only = |this: Auto| (what == this).then_some(!on);
                let (all_transcribe, all_ads, chapters) = (only(Auto::Transcribe), only(Auto::Ads), only(Auto::Chapters));
                toggling.set(true);
                wasm_bindgen_futures::spawn_local(async move {
                    if let Err(e) = call_set_ai_auto_defaults(&server_name, &api_key, all_transcribe, all_ads, None, chapters).await {
                        Dispatch::<NotificationState>::global()
                            .reduce_mut(|s| s.error_message = Some(format!("{}: {}", err_msg, e)));
                    }
                    toggling.set(false);
                    refresh.set(*refresh + 1);
                });
            })
        };
        html! {
            <div class="settings-row">
                <div>
                    <div class="settings-row-label">{ label }</div>
                    <div class="settings-row-desc">{ desc }</div>
                </div>
                <div class="settings-row-control">
                    <label class="toggle">
                        <input type="checkbox" checked={on} disabled={*toggling || !*checked} {onclick} />
                        <span class="toggle-track"><span class="toggle-thumb"></span></span>
                    </label>
                </div>
            </div>
        }
    };
    // Which episodes both switches cover; older servers only know new ones.
    let auto_when_row = ai_status.auto_queued_only.map(|queued_only| {
        let onchange = {
            let (server_name, api_key) = (server_name.clone(), api_key.clone());
            let (toggling, refresh) = (toggling.clone(), refresh.clone());
            let err_msg = i18n.t("ai_settings.save_error").to_string();
            Callback::from(move |e: Event| {
                let Some(server_name) = server_name.clone() else { return };
                let queued = e.target_unchecked_into::<web_sys::HtmlSelectElement>().value() == "queued";
                let (api_key, toggling, refresh, err_msg) = (api_key.clone(), toggling.clone(), refresh.clone(), err_msg.clone());
                toggling.set(true);
                wasm_bindgen_futures::spawn_local(async move {
                    if let Err(e) = call_set_ai_auto_defaults(&server_name, &api_key, None, None, Some(queued), None).await {
                        Dispatch::<NotificationState>::global()
                            .reduce_mut(|s| s.error_message = Some(format!("{}: {}", err_msg, e)));
                    }
                    toggling.set(false);
                    refresh.set(*refresh + 1);
                });
            })
        };
        html! {
            <div class="settings-row">
                <div>
                    <div class="settings-row-label">{ i18n.t("ai_settings.auto_when") }</div>
                    <div class="settings-row-desc">{ i18n.t("ai_settings.auto_when_desc") }</div>
                </div>
                <div class="settings-row-control">
                    <select class="select" style="width:280px;max-width:60vw;" disabled={*toggling || !*checked} {onchange}
                        aria-label={i18n.t("ai_settings.auto_when")}>
                        <option value="new" selected={!queued_only}>{ i18n.t("ai_settings.auto_when_new") }</option>
                        <option value="queued" selected={queued_only}>{ i18n.t("ai_settings.auto_when_queued") }</option>
                    </select>
                </div>
            </div>
        }
    });
    let auto_rows = html! {
        <>
            { auto_row(i18n.t("ai_settings.auto_transcribe_all"), i18n.t("ai_settings.auto_transcribe_all_desc"),
                ai_status.auto_transcribe_all, Auto::Transcribe) }
            { auto_row(i18n.t("ai_settings.auto_detect_ads_all"), i18n.t("ai_settings.auto_detect_ads_all_desc"),
                ai_status.auto_detect_ads_all, Auto::Ads) }
            if ai_status.auto_transcribe_all { { auto_when_row.unwrap_or_default() } }
            if let Some(on) = ai_status.auto_chapters {
                { auto_row(i18n.t("ai_settings.auto_chapters"), i18n.t("ai_settings.auto_chapters_desc"), on, Auto::Chapters) }
            }
            <SemanticSettings />
        </>
    };

    // Turned off: admins get only the switch back on; nothing else AI is shown.
    if !ai_status.enabled {
        return if *is_admin { enabled_row } else { html! {} };
    }

    // Live AI job queue (transcription, ad detection, model pulls).
    let ai_tasks: Vec<_> = notif_state
        .active_tasks
        .clone()
        .unwrap_or_default()
        .into_iter()
        .filter(|t| matches!(t.r#type.as_str(), "transcribe_episode" | "detect_ads" | "pull_model"))
        .collect();
    let ai_count = ai_tasks.len();

    // Job-queue modal open/close handlers.
    let open_queue = {
        let queue_open = queue_open.clone();
        Callback::from(move |_: MouseEvent| queue_open.set(true))
    };

    // The list of job rows shared by the modal body (empty-state handled by caller).
    let job_rows: Html = ai_tasks
        .iter()
        .map(|t| {
            let label = t.item_id.clone().unwrap_or_else(|| t.task_id.clone());
            // task.progress is already a 0–100 percentage.
            let pct = t.progress.round().clamp(0.0, 100.0) as i32;
            let kind = match t.r#type.as_str() {
                "detect_ads" => i18n.t("ai_settings.job_ads"),
                "pull_model" => i18n.t("ai_settings.job_pull"),
                _ => i18n.t("ai_settings.job_transcribe"),
            };
            let failed = t.status.as_str() == "FAILED";
            // Prefer the operation message (e.g. "Transcribing…" or the failure detail) from
            // details; the raw `status` enum is download-centric ("DOWNLOADING").
            let status_label = t
                .details
                .as_ref()
                .and_then(|d| d.get("status_text").cloned())
                .unwrap_or_else(|| match t.status.as_str() {
                    "SUCCESS" => i18n.t("ai_settings.done").to_string(),
                    "FAILED" => i18n.t("ai_settings.failed").to_string(),
                    _ => i18n.t("ai_settings.running").to_string(),
                });
            let status_color = if failed {
                "var(--error-color)"
            } else {
                "var(--text-secondary-color)"
            };
            html! {
                <li class="ai-queue-item" style="padding:8px 0;border-bottom:1px solid rgba(255,255,255,.06);">
                    <div class="flex items-center justify-between text-sm">
                        <span class="settings-row-label" style="min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">{ format!("{} {}", kind, label) }</span>
                        <span style={format!("color:{};font-weight:500;white-space:nowrap;margin-left:12px;", status_color)}>{ format!("{}%", pct) }</span>
                    </div>
                    <div style={format!("font-size:12px;color:{};margin-top:2px;word-break:break-word;", status_color)}>{ status_label }</div>
                    if !failed {
                        <div style="height:4px;border-radius:var(--radius-full);background:var(--unfilled-color);margin-top:6px;overflow:hidden;">
                            <div style={format!("height:100%;width:{}%;background:var(--accent-color);transition:width var(--dur-base);", pct)}></div>
                        </div>
                    }
                </li>
            }
        })
        .collect::<Html>();

    let on_clear_asr_api_key = {
        let clear_asr_api_key = clear_asr_api_key.clone();
        let asr_api_key = asr_api_key.clone();
        Callback::from(move |_: MouseEvent| {
            asr_api_key.set(String::new());
            clear_asr_api_key.set(!*clear_asr_api_key);
        })
    };
    let remote_asr = *asr_backend == "openai";
    let asr_key_placeholder = if *clear_asr_api_key {
        i18n.t("ai_settings.api_key_will_clear").to_string()
    } else if *has_asr_api_key {
        i18n.t("ai_settings.api_key_set").to_string()
    } else {
        String::new()
    };
    let text_row = |label: String, desc: Option<String>, placeholder: &str, handle: &UseStateHandle<String>| -> Html {
        html! {
            <div class="settings-row">
                <div>
                    <div class="settings-row-label">{ label }</div>
                    if let Some(desc) = desc { <div class="settings-row-desc">{ desc }</div> }
                </div>
                <div class="settings-row-control">
                    <input type="text" class="input" style="width:280px;max-width:60vw;"
                        placeholder={placeholder.to_string()}
                        value={(**handle).clone()} oninput={set_from_input(handle.clone())} />
                </div>
            </div>
        }
    };

    let whisper_opts = models.whisper.clone();
    let transcription_rows = html! {
        <>
            <div class="settings-row">
                <div>
                    <div class="settings-row-label">{ i18n.t("ai_settings.transcription_backend") }</div>
                    <div class="settings-row-desc">{ i18n.t("ai_settings.transcription_backend_desc") }</div>
                </div>
                <div class="settings-row-control">
                    <select class="select" style="width:280px;max-width:60vw;"
                        onchange={set_from_select(asr_backend.clone())} value={(*asr_backend).clone()}>
                        <option value="sidecar" selected={!remote_asr}>
                            { i18n.t("ai_settings.asr_backend_sidecar") }
                        </option>
                        <option value="openai" selected={remote_asr}>
                            { i18n.t("ai_settings.asr_backend_openai") }
                        </option>
                    </select>
                </div>
            </div>
            if remote_asr {
                { text_row(i18n.t("ai_settings.transcription_url"),
                    Some(i18n.t("ai_settings.transcription_url_desc")), "http://whisper:8000/v1", &asr_url) }
                <div class="settings-row">
                    <div><div class="settings-row-label">{ i18n.t("ai_settings.transcription_api_key") }</div></div>
                    <div class="settings-row-control">
                        <input type="password" class="input" style="width:280px;max-width:60vw;"
                            placeholder={asr_key_placeholder} disabled={*clear_asr_api_key}
                            value={(*asr_api_key).clone()} oninput={set_from_input(asr_api_key.clone())} />
                        if *has_asr_api_key {
                            <button class="btn btn-secondary" onclick={on_clear_asr_api_key}>
                                { if *clear_asr_api_key {
                                    i18n.t("ai_settings.keep_api_key")
                                } else {
                                    i18n.t("ai_settings.clear_api_key")
                                } }
                            </button>
                        }
                    </div>
                </div>
                { text_row(i18n.t("ai_settings.transcription_remote_model"), None, "whisper-1", &asr_model) }
                { text_row(i18n.t("ai_settings.transcription_language"),
                    Some(i18n.t("ai_settings.transcription_language_desc")), "en", &asr_language) }
                { text_row(i18n.t("ai_settings.transcription_chunk_seconds"),
                    Some(i18n.t("ai_settings.transcription_chunk_seconds_desc")), "600", &asr_chunk_seconds) }
                { text_row(i18n.t("ai_settings.transcription_at_once"),
                    Some(i18n.t("ai_settings.transcription_at_once_desc")), "1", &asr_at_once) }
            } else {
                <div class="settings-row">
                    <div>
                        <div class="settings-row-label">{ i18n.t("ai_settings.transcription_model") }</div>
                    </div>
                    <div class="settings-row-control">
                        <select class="select" style="width:280px;max-width:60vw;"
                            onchange={set_from_select(transcription_model.clone())}
                            value={(*transcription_model).clone()}>
                            { for whisper_opts.iter().map(|m| html! {
                                <option value={m.clone()} selected={*transcription_model == *m}>{ m.clone() }</option>
                            }) }
                        </select>
                    </div>
                </div>
            }
        </>
    };

    let backend = (*llm_backend).clone();
    let local_opts = models.llm_local.clone();

    html! {
        <>
            if *is_admin { { enabled_row } { auto_rows } }
            // ---- Service status ----
            <div class="settings-row">
                <div>
                    <div class="settings-row-label">{ i18n.t("ai_settings.ai_service") }</div>
                </div>
                <div class="settings-row-control">{ connection_badge }</div>
            </div>

            <div class="settings-section-subhead">{ i18n.t("ai_settings.capabilities") }</div>
            { capability_row(i18n.t("ai_settings.transcription").to_string(), ai_status.transcription_ready) }
            { capability_row(i18n.t("ai_settings.ad_removal").to_string(), ai_status.ad_removal_ready) }

            {
                if *is_admin {
                    html! {
                        <>
                            // ---- Transcription ----
                            <div class="settings-section-subhead">{ i18n.t("ai_settings.transcription") }</div>
                            { transcription_rows }

                            // ---- Ad detection ----
                            <div class="settings-section-subhead">{ i18n.t("ai_settings.section_ad_detection") }</div>
                            <div class="settings-row">
                                <div class="ep-ad-notice" style="margin-top:0;">
                                    <i class="ph ph-info"></i>
                                    <div class="ep-ad-notice-body"><span>{ i18n.t("ai_settings.dynamic_ads_note") }</span></div>
                                </div>
                            </div>
                            {
                                // Ad removal has no default model — tell the admin how to enable it.
                                if !ai_status.ad_removal_ready {
                                    let hint = if ai_status.connected {
                                        i18n.t("ai_settings.ad_removal_hint")
                                    } else {
                                        i18n.t("ai_settings.ad_removal_hint_remote")
                                    };
                                    html! {
                                        <div class="settings-row">
                                            <div><div class="settings-row-desc">{ hint }</div></div>
                                        </div>
                                    }
                                } else { html! {} }
                            }
                            <div class="settings-row">
                                <div>
                                    <div class="settings-row-label">{ i18n.t("ai_settings.llm_backend") }</div>
                                    if backend != "local" {
                                        <div class="settings-row-desc">{ i18n.t("ai_settings.llm_remote_desc") }</div>
                                    }
                                    // Said only where there's something to ask.
                                    if ai_status.ask_ready {
                                        <div class="settings-row-desc">{ i18n.t("ai_settings.llm_also_asks") }</div>
                                    }
                                </div>
                                <div class="settings-row-control">
                                    <select class="select" style="width:280px;max-width:60vw;"
                                        onchange={set_from_select(llm_backend.clone())} value={backend.clone()}>
                                        // The bundled model runs in the AI container.
                                        if ai_status.connected || backend == "local" {
                                            <option value="local" selected={backend == "local"}>
                                                { i18n.t("ai_settings.backend_local") }
                                            </option>
                                        }
                                        <option value="remote" selected={backend == "remote"}>{ i18n.t("ai_settings.backend_remote") }</option>
                                        <option value="anthropic" selected={backend == "anthropic"}>{ i18n.t("ai_settings.backend_anthropic") }</option>
                                    </select>
                                </div>
                            </div>

                            {
                                if backend == "remote" || backend == "anthropic" {
                                    let (url_ph, model_ph) = if backend == "anthropic" {
                                        ("https://api.z.ai/api/anthropic", "glm-4.6")
                                    } else {
                                        ("http://ollama:11434/v1", "qwen2.5:3b")
                                    };
                                    html! {
                                        <>
                                            <div class="settings-row">
                                                <div><div class="settings-row-label">{ i18n.t("ai_settings.llm_url") }</div></div>
                                                <div class="settings-row-control">
                                                    <input type="text" class="input" style="width:280px;max-width:60vw;" placeholder={url_ph}
                                                        value={(*llm_url).clone()} oninput={set_from_input(llm_url.clone())} />
                                                </div>
                                            </div>
                                            <div class="settings-row">
                                                <div><div class="settings-row-label">{ i18n.t("ai_settings.llm_model_name") }</div></div>
                                                <div class="settings-row-control">
                                                    <input type="text" class="input" style="width:280px;max-width:60vw;" placeholder={model_ph}
                                                        value={(*llm_model).clone()} oninput={set_from_input(llm_model.clone())} />
                                                </div>
                                            </div>
                                            <div class="settings-row">
                                                <div><div class="settings-row-label">{ i18n.t("ai_settings.llm_api_key") }</div></div>
                                                <div class="settings-row-control">
                                                    <input type="password" class="input" style="width:280px;max-width:60vw;"
                                                        placeholder={ if *has_api_key { i18n.t("ai_settings.api_key_set").to_string() } else { String::new() } }
                                                        value={(*llm_api_key).clone()} oninput={set_from_input(llm_api_key.clone())} />
                                                </div>
                                            </div>
                                        </>
                                    }
                                } else {
                                    html! {
                                        <div class="settings-row">
                                            <div><div class="settings-row-label">{ i18n.t("ai_settings.llm_local_model") }</div></div>
                                            <div class="settings-row-control">
                                                <select class="select" style="width:280px;max-width:60vw;"
                                                    onchange={set_from_select(llm_model.clone())} value={(*llm_model).clone()}>
                                                    <option value="" selected={(*llm_model).is_empty()}>{ i18n.t("ai_settings.select_model") }</option>
                                                    { for local_opts.iter().map(|m| html!{ <option value={m.clone()} selected={*llm_model == *m}>{ m.clone() }</option> }) }
                                                </select>
                                            </div>
                                        </div>
                                    }
                                }
                            }

                            <div class="settings-row">
                                <div></div>
                                <div class="settings-row-control">
                                    <button class="btn btn-primary" onclick={on_save} disabled={*saving}>
                                        <i class="ph ph-floppy-disk"></i>
                                        <span>{ if *saving { i18n.t("ai_settings.saving") } else { i18n.t("ai_settings.save") } }</span>
                                    </button>
                                </div>
                            </div>

                            // ---- Pull a model (into the AI container) ----
                            if ai_status.connected {
                                <div class="settings-section-subhead">{ i18n.t("ai_settings.pull_model") }</div>
                                <div class="settings-row">
                                    <div>
                                        <div class="settings-row-label">{ i18n.t("ai_settings.pull_model") }</div>
                                    </div>
                                    <div class="settings-row-control" style="flex-wrap:wrap;">
                                        <select class="select" style="width:200px;" onchange={set_from_select(pull_kind.clone())} value={(*pull_kind).clone()}>
                                            <option value="gguf" selected={*pull_kind == "gguf"}>{ "GGUF (Hugging Face)" }</option>
                                            <option value="whisper" selected={*pull_kind == "whisper"}>{ "Whisper" }</option>
                                            <option value="ollama" selected={*pull_kind == "ollama"}>{ "Ollama" }</option>
                                        </select>
                                        {
                                            if *pull_kind == "gguf" {
                                                html! {
                                                    <>
                                                        <input type="text" class="input" style="width:200px;" placeholder={i18n.t("ai_settings.hf_repo").to_string()} value={(*pull_repo).clone()} oninput={set_from_input(pull_repo.clone())} />
                                                        <input type="text" class="input" style="width:200px;" placeholder={i18n.t("ai_settings.hf_filename").to_string()} value={(*pull_filename).clone()} oninput={set_from_input(pull_filename.clone())} />
                                                    </>
                                                }
                                            } else {
                                                html! {
                                                    <input type="text" class="input" style="width:200px;" placeholder={i18n.t("ai_settings.model_name").to_string()} value={(*pull_model).clone()} oninput={set_from_input(pull_model.clone())} />
                                                }
                                            }
                                        }
                                        <button class="btn btn-primary" onclick={on_pull}>
                                            <i class="ph ph-download-simple"></i>
                                            <span>{ i18n.t("ai_settings.pull") }</span>
                                        </button>
                                    </div>
                                </div>
                            }
                        </>
                    }
                } else { html! {} }
            }

            // ---- Job queue (opens in a modal) ----
            <div class="settings-section-subhead">{ i18n.t("ai_settings.queue") }</div>
            <div class="settings-row">
                <div>
                    <div class="settings-row-desc">
                        { if ai_count == 0 { i18n.t("ai_settings.no_active_jobs") } else { i18n.t("ai_settings.queue") } }
                    </div>
                </div>
                <div class="settings-row-control">
                    <button class="btn btn-secondary" onclick={open_queue}>
                        <i class="ph ph-list-checks"></i>
                        <span>{ format!("{} ({})", i18n.t("ai_settings.view_queue"), ai_count) }</span>
                    </button>
                </div>
            </div>

            {
                if *queue_open {
                    html! {
                        <Modal
                            title={i18n.t("ai_settings.queue")}
                            icon={Some(AttrValue::Static("ph-list-checks"))}
                            on_close={{
                                let queue_open = queue_open.clone();
                                Callback::from(move |_: ()| queue_open.set(false))
                            }}
                        >
                            {
                                if ai_count == 0 {
                                    html! { <div class="pm-list-empty">{ i18n.t("ai_settings.no_active_jobs") }</div> }
                                } else {
                                    html! { <ul style="list-style:none;margin:0;padding:0;">{ job_rows }</ul> }
                                }
                            }
                        </Modal>
                    }
                } else { html! {} }
            }
        </>
    }
}
