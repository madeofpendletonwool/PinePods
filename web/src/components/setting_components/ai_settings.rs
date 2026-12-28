//! Settings: AI. Whether the optional pinepods-ai container is connected, what runs on its own, where
//! transcription and the language model run, model downloads, and the running jobs.

use super::ui::{
    chip, field, heading, loading, options, row, save_bar, say, say_failed, segments, switch_row, use_account,
    use_form, Form, Tone,
};
use crate::components::context::NotificationState;
use crate::components::i18n::use_translation;
use crate::components::modal::label_text;
use crate::requests::pod_req::{
    call_ai_pull_model, call_get_ai_models, call_get_ai_settings, call_get_ai_status_full,
    call_set_ai_auto_defaults, call_set_ai_enabled, call_update_ai_settings, AiModels, AiPullModelRequest,
    AiSettingsUpdate, AiStatus,
};
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;
use yewdux::prelude::*;

const JOBS: &[&str] = &["transcribe_episode", "detect_ads", "pull_model"];

/// A switch that saves itself.
#[derive(Clone, Copy, PartialEq)]
enum Change {
    Enabled(bool),
    Transcribe(bool),
    Ads(bool),
    QueuedOnly(bool),
    Chapters(bool),
}

#[derive(Clone, PartialEq, Default)]
struct Setup {
    /// "sidecar" (the AI container) or "openai".
    asr_backend: String,
    whisper_model: String,
    asr_url: String,
    asr_model: String,
    asr_language: String,
    asr_chunk_seconds: String,
    asr_at_once: String,
    /// Keys are never sent back; blank keeps the saved one.
    asr_key: String,
    clear_asr_key: bool,
    /// "local", "remote" or "anthropic".
    llm_backend: String,
    llm_model: String,
    llm_url: String,
    llm_key: String,
    /// Ad detection prompt overrides; empty uses the default.
    ad_system_prompt: String,
    ad_instruction: String,
}

fn filled(value: &str) -> Option<String> {
    Some(value.trim().to_string()).filter(|v| !v.is_empty())
}

impl Setup {
    fn update(&self) -> AiSettingsUpdate {
        AiSettingsUpdate {
            transcription_model: self.whisper_model.clone(),
            llm_backend: self.llm_backend.clone(),
            llm_model: filled(&self.llm_model),
            llm_url: filled(&self.llm_url),
            llm_api_key: filled(&self.llm_key),
            clear_api_key: false,
            whisper_device: None,
            whisper_compute_type: None,
            transcription_backend: Some(self.asr_backend.clone()),
            transcription_url: Some(self.asr_url.trim().to_string()),
            transcription_api_key: filled(&self.asr_key),
            clear_transcription_api_key: self.clear_asr_key,
            transcription_remote_model: Some(self.asr_model.trim().to_string()),
            transcription_language: Some(self.asr_language.trim().to_string()),
            transcription_chunk_seconds: self.asr_chunk_seconds.trim().parse().ok(),
            transcription_at_once: self.asr_at_once.trim().parse().ok(),
            ad_system_prompt: Some(self.ad_system_prompt.trim().to_string()),
            ad_instruction: Some(self.ad_instruction.trim().to_string()),
        }
    }
}

/// The models to pick from, with the chosen one even if it's no longer installed.
fn model_choices(installed: &[String], current: &str) -> Vec<(String, String)> {
    let missing = (!current.is_empty() && !installed.iter().any(|m| m == current)).then(|| current.to_string());
    installed.iter().cloned().chain(missing).map(|m| (m.clone(), m)).collect()
}

#[function_component(AiSettings)]
pub fn ai_settings() -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let status = use_state(|| None::<AiStatus>);
    let models = use_state(AiModels::default);
    // Only admins can load it.
    let form: Form<Setup> = use_form();
    // Whether the server has a key for transcription, and for the language model.
    let has_keys = use_state(|| (false, false));
    // The built-in ad detection prompts, shown as placeholders.
    let ad_defaults = use_state(|| (String::new(), String::new()));
    let busy = use_state(|| false);
    let saving = use_state(|| false);
    // Bumped to read the status again, and the form as well.
    let reload_status = use_state(|| 0u32);
    let reload_form = use_state(|| 0u32);

    {
        let status = status.clone();
        use_effect_with((account.clone(), *reload_status, *reload_form), move |(account, ..)| {
            if let Some((server, key, _)) = account.clone() {
                spawn_local(async move {
                    let found = call_get_ai_status_full(&server, &Some(key)).await;
                    status.set(Some(found.unwrap_or_default()));
                });
            }
        });
    }
    {
        let (form, has_keys, models, ad_defaults) = (form.clone(), has_keys.clone(), models.clone(), ad_defaults.clone());
        use_effect_with((account.clone(), *reload_form), move |(account, _)| {
            if let Some((server, key, _)) = account.clone() {
                spawn_local(async move {
                    let key = Some(key);
                    let Ok(s) = call_get_ai_settings(&server, &key).await else { return };
                    has_keys.set((s.has_transcription_api_key, s.has_api_key));
                    ad_defaults.set((s.ad_system_prompt_default, s.ad_instruction_default));
                    form.load(Setup {
                        asr_backend: if s.transcription_backend == "openai" { "openai" } else { "sidecar" }.to_string(),
                        whisper_model: s.transcription_model,
                        asr_url: s.transcription_url.unwrap_or_default(),
                        asr_model: s.transcription_remote_model.unwrap_or_default(),
                        asr_language: s.transcription_language.unwrap_or_default(),
                        asr_chunk_seconds: s.transcription_chunk_seconds.unwrap_or(600).to_string(),
                        asr_at_once: s.transcription_at_once.unwrap_or(1).to_string(),
                        asr_key: String::new(),
                        clear_asr_key: false,
                        llm_backend: s.llm_backend,
                        llm_model: s.llm_model.unwrap_or_default(),
                        llm_url: s.llm_url.unwrap_or_default(),
                        llm_key: String::new(),
                        ad_system_prompt: s.ad_system_prompt.unwrap_or_default(),
                        ad_instruction: s.ad_instruction.unwrap_or_default(),
                    });
                    if let Ok(found) = call_get_ai_models(&server, &key, None).await {
                        models.set(found);
                    }
                });
            }
        });
    }

    let change = {
        let (account, status, busy, reload_status) = (account.clone(), status.clone(), busy.clone(), reload_status.clone());
        let failed = i18n.t("ai_settings.save_error");
        Callback::from(move |change: Change| {
            let (Some((server, key, _)), Some(before)) = (account.clone(), (*status).clone()) else { return };
            // Shown right away, and read back from the server after.
            let mut now = before.clone();
            match change {
                Change::Enabled(on) => now.enabled = on,
                Change::Transcribe(on) => now.auto_transcribe_all = on,
                Change::Ads(on) => now.auto_detect_ads_all = on,
                Change::QueuedOnly(on) => now.auto_queued_only = Some(on),
                Change::Chapters(on) => now.auto_chapters = Some(on),
            }
            status.set(Some(now));
            let (status, busy, reload_status, failed) = (status.clone(), busy.clone(), reload_status.clone(), failed.clone());
            busy.set(true);
            spawn_local(async move {
                let key = Some(key);
                let (mut transcribe, mut ads, mut queued, mut chapters) = (None, None, None, None);
                match change {
                    Change::Enabled(_) => {}
                    Change::Transcribe(on) => transcribe = Some(on),
                    Change::Ads(on) => ads = Some(on),
                    Change::QueuedOnly(on) => queued = Some(on),
                    Change::Chapters(on) => chapters = Some(on),
                }
                let sent = match change {
                    Change::Enabled(on) => call_set_ai_enabled(&server, &key, on).await.map(|_| ()),
                    _ => call_set_ai_auto_defaults(&server, &key, transcribe, ads, queued, chapters).await.map(|_| ()),
                };
                match sent {
                    Ok(()) => reload_status.set(*reload_status + 1),
                    Err(e) => {
                        status.set(Some(before));
                        say_failed(&failed, e);
                    }
                }
                busy.set(false);
            });
        })
    };
    let on_save = {
        let (account, form, saving, reload_form) = (account.clone(), form.clone(), saving.clone(), reload_form.clone());
        let (saved, failed) = (i18n.t("ai_settings.saved"), i18n.t("ai_settings.save_error"));
        Callback::from(move |_: ()| {
            let Some((server, key, _)) = account.clone().filter(|_| !*saving) else { return };
            let update = form.update();
            let (saving, reload_form, saved, failed) = (saving.clone(), reload_form.clone(), saved.clone(), failed.clone());
            saving.set(true);
            spawn_local(async move {
                match call_update_ai_settings(&server, &Some(key), &update).await {
                    Ok(_) => {
                        say(saved);
                        reload_form.set(*reload_form + 1);
                    }
                    Err(e) => say_failed(&failed, e),
                }
                saving.set(false);
            });
        })
    };

    let Some(ai) = (*status).clone() else { return loading() };
    let is_admin = form.loaded();
    let set = |make: fn(bool) -> Change| change.reform(make);
    let enabled_row = switch_row(i18n.t("ai_settings.enable_ai"), Some(i18n.t("ai_settings.enable_ai_desc")), ai.enabled,
        *busy, set(Change::Enabled));
    // Turned off: admins get only the switch back on; nothing else AI is shown.
    if !ai.enabled {
        return if is_admin { enabled_row } else { html! {} };
    }

    // With transcription and ad detection both on external services, an absent container is fine.
    let connection = if ai.connected {
        chip(i18n.t("ai_settings.connected"), Tone::Good)
    } else if ai.remote_transcription && ai.remote_ad_detection {
        chip(i18n.t("ai_settings.not_used"), Tone::Plain)
    } else {
        chip(i18n.t("ai_settings.not_connected"), Tone::Bad)
    };
    let capability = |label: &str, ready: bool| {
        let state = i18n.t(if ready { "ai_settings.ready" } else { "ai_settings.not_configured" });
        html! {
            <div class="st-stat">
                <span>{ i18n.t(label) }</span>
                { chip(state, if ready { Tone::Good } else { Tone::Plain }) }
            </div>
        }
    };
    let overview = html! {
        <div class="st-form">
            <div class="st-stats">
                <div class="st-stat"><span>{ label_text(&i18n.t("ai_settings.ai_service")) }</span>{ connection }</div>
                { capability("ai_settings.transcription", ai.transcription_ready) }
                { capability("ai_settings.ad_removal", ai.ad_removal_ready) }
            </div>
        </div>
    };
    if !is_admin {
        return html! { <>{ overview }<Jobs /></> };
    }

    let on_when = change.reform(|picked: String| Change::QueuedOnly(picked == "queued"));
    let automatic = html! {
        <>
            { heading(i18n.t("ai_settings.automatic"), None, html! {}) }
            { switch_row(i18n.t("ai_settings.auto_transcribe_all"), Some(i18n.t("ai_settings.auto_transcribe_all_desc")),
                ai.auto_transcribe_all, *busy, set(Change::Transcribe)) }
            { switch_row(i18n.t("ai_settings.auto_detect_ads_all"), Some(i18n.t("ai_settings.auto_detect_ads_all_desc")),
                ai.auto_detect_ads_all, *busy, set(Change::Ads)) }
            // Which episodes both switches cover; older servers only know new ones.
            if let Some(queued_only) = ai.auto_queued_only.filter(|_| ai.auto_transcribe_all) {
                { row(i18n.t("ai_settings.auto_when"), Some(i18n.t("ai_settings.auto_when_desc")),
                    segments(&i18n.t("ai_settings.auto_when"),
                        &[("new", i18n.t("ai_settings.auto_when_new")), ("queued", i18n.t("ai_settings.auto_when_queued"))],
                        if queued_only { "queued" } else { "new" }, on_when)) }
            }
            if let Some(on) = ai.auto_chapters {
                { switch_row(i18n.t("ai_settings.auto_chapters"), Some(i18n.t("ai_settings.auto_chapters_desc")), on, *busy,
                    set(Change::Chapters)) }
            }
        </>
    };

    let text = |label: &str, hint: Option<&str>, placeholder: &str, value: &str, set: fn(&mut Setup, String)| {
        field(i18n.t(label), hint.map(|key| i18n.t(key)), None, html! {
            <input type="text" class="input" autocapitalize="none" placeholder={placeholder.to_string()} value={value.to_string()}
                oninput={form.typed(set)} />
        })
    };
    let (has_asr_key, has_llm_key) = *has_keys;
    let key_placeholder = |saved: bool| if saved { i18n.t("ai_settings.api_key_set") } else { String::new() };

    let transcription = if form.asr_backend == "openai" {
        let on_clear = {
            let form = form.clone();
            Callback::from(move |_: MouseEvent| form.edit(|f| {
                f.clear_asr_key = !f.clear_asr_key;
                f.asr_key.clear();
            }))
        };
        let placeholder = if form.clear_asr_key { i18n.t("ai_settings.api_key_will_clear") } else { key_placeholder(has_asr_key) };
        html! {
            <>
                { text("ai_settings.transcription_url", Some("ai_settings.transcription_url_desc"), "http://whisper:8000/v1",
                    &form.asr_url, |f, v| f.asr_url = v) }
                { text("ai_settings.transcription_remote_model", None, "whisper-1", &form.asr_model, |f, v| f.asr_model = v) }
                { field(i18n.t("ai_settings.transcription_api_key"), None, None, html! {
                    <span class="st-input-row">
                        <input type="password" class="input" autocomplete="new-password" {placeholder} disabled={form.clear_asr_key}
                            value={form.asr_key.clone()} oninput={form.typed(|f, v| f.asr_key = v)} />
                        if has_asr_key {
                            <button type="button" class="pm-btn" onclick={on_clear}>
                                { i18n.t(if form.clear_asr_key { "ai_settings.keep_api_key" } else { "ai_settings.clear_api_key" }) }
                            </button>
                        }
                    </span>
                }) }
                { text("ai_settings.transcription_language", Some("ai_settings.transcription_language_desc"), "en",
                    &form.asr_language, |f, v| f.asr_language = v) }
                { text("ai_settings.transcription_chunk_seconds", Some("ai_settings.transcription_chunk_seconds_desc"), "600",
                    &form.asr_chunk_seconds, |f, v| f.asr_chunk_seconds = v) }
                { text("ai_settings.transcription_at_once", Some("ai_settings.transcription_at_once_desc"), "1",
                    &form.asr_at_once, |f, v| f.asr_at_once = v) }
            </>
        }
    } else {
        let choices = model_choices(&models.whisper, &form.whisper_model);
        field(i18n.t("ai_settings.transcription_model"), None, None, html! {
            <select class="select" onchange={form.picked(|f, v| f.whisper_model = v)}>
                { options(choices.iter().map(|(value, name)| (value.as_str(), name.clone())), &form.whisper_model) }
            </select>
        })
    };

    let mut backends = Vec::new();
    // The bundled model runs in the AI container.
    if ai.connected || form.saved().llm_backend == "local" {
        backends.push(("local", i18n.t("ai_settings.backend_local")));
    }
    backends.push(("remote", i18n.t("ai_settings.backend_remote")));
    backends.push(("anthropic", i18n.t("ai_settings.backend_anthropic")));
    let language_model = if form.llm_backend == "local" {
        let choices = model_choices(&models.llm_local, &form.llm_model);
        let none = [("", i18n.t("ai_settings.select_model"))];
        field(i18n.t("ai_settings.llm_local_model"), None, None, html! {
            <select class="select" onchange={form.picked(|f, v| f.llm_model = v)}>
                { options(none.into_iter().chain(choices.iter().map(|(value, name)| (value.as_str(), name.clone()))), &form.llm_model) }
            </select>
        })
    } else {
        let (url, model) = if form.llm_backend == "anthropic" {
            ("https://api.z.ai/api/anthropic", "glm-4.6")
        } else {
            ("http://ollama:11434/v1", "qwen2.5:3b")
        };
        html! {
            <>
                { text("ai_settings.llm_url", None, url, &form.llm_url, |f, v| f.llm_url = v) }
                { text("ai_settings.llm_model_name", None, model, &form.llm_model, |f, v| f.llm_model = v) }
                { field(i18n.t("ai_settings.llm_api_key"), None, None, html! {
                    <input type="password" class="input" autocomplete="new-password" placeholder={key_placeholder(has_llm_key)}
                        value={form.llm_key.clone()} oninput={form.typed(|f, v| f.llm_key = v)} />
                }) }
            </>
        }
    };
    let llm_about = {
        let mut about = Vec::new();
        if form.llm_backend != "local" {
            about.push(i18n.t("ai_settings.llm_remote_desc"));
        }
        // Said only where there's something to ask.
        if ai.ask_ready {
            about.push(i18n.t("ai_settings.llm_also_asks"));
        }
        // There's no default model, so say how to get one.
        if !ai.ad_removal_ready {
            about.push(i18n.t(if ai.connected { "ai_settings.ad_removal_hint" } else { "ai_settings.ad_removal_hint_remote" }));
        }
        Some(about.join(" ")).filter(|about| !about.is_empty())
    };

    html! {
        <>
            { enabled_row }
            { overview }
            { automatic }

            { heading(i18n.t("ai_settings.transcription"), Some(i18n.t("ai_settings.transcription_backend_desc")), html! {}) }
            <div class="st-form">
                { segments(&i18n.t("ai_settings.transcription_backend"),
                    &[("sidecar", i18n.t("ai_settings.asr_backend_sidecar")), ("openai", i18n.t("ai_settings.asr_backend_openai"))],
                    &form.asr_backend, form.set(|f, v| f.asr_backend = v)) }
                <div class="pm-form-grid">{ transcription }</div>
            </div>

            { heading(i18n.t("ai_settings.section_ad_detection"), llm_about, html! {}) }
            <div class="st-form">
                { segments(&i18n.t("ai_settings.llm_backend"), &backends, &form.llm_backend, form.set(|f, v| f.llm_backend = v)) }
                <div class="pm-form-grid">{ language_model }</div>
                { field(i18n.t("ai_settings.ad_prompt"), Some(i18n.t("ai_settings.ad_prompt_desc")), None, html! {
                    <textarea class="input" rows="5" placeholder={ad_defaults.0.clone()}
                        value={form.ad_system_prompt.clone()} oninput={form.typed(|f, v| f.ad_system_prompt = v)} />
                }) }
                { field(i18n.t("ai_settings.ad_instruction"), Some(i18n.t("ai_settings.ad_instruction_desc")), None, html! {
                    <textarea class="input" rows="4" placeholder={ad_defaults.1.clone()}
                        value={form.ad_instruction.clone()} oninput={form.typed(|f, v| f.ad_instruction = v)} />
                }) }
                <p class="pm-hint"><i class="ph ph-info"></i>{ " " }{ i18n.t("ai_settings.dynamic_ads_note") }</p>
            </div>
            { save_bar(&i18n, &form, *saving, on_save) }

            if ai.connected { <PullModel llm_url={form.llm_url.clone()} /> }
            <Jobs />
        </>
    }
}

#[derive(Clone, PartialEq, Default)]
struct Pull {
    kind: String,
    model: String,
    repo: String,
    filename: String,
}

#[derive(Properties, PartialEq)]
struct PullModelProps {
    /// Where Ollama is.
    llm_url: String,
}

/// Downloads a model into the AI container, or onto an Ollama server.
#[function_component(PullModel)]
fn pull_model(props: &PullModelProps) -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let form: Form<Pull> = use_form();
    let busy = use_state(|| false);

    let kind = if form.kind.is_empty() { "gguf" } else { form.kind.as_str() };
    let ready = if kind == "gguf" {
        filled(&form.repo).is_some() && filled(&form.filename).is_some()
    } else {
        filled(&form.model).is_some()
    };
    let onsubmit = {
        let (form, busy) = (form.clone(), busy.clone());
        let request = AiPullModelRequest {
            kind: kind.to_string(),
            model: form.model.trim().to_string(),
            repo: filled(&form.repo),
            filename: filled(&form.filename),
            url: filled(&props.llm_url).filter(|_| kind == "ollama"),
        };
        let (started, failed) = (i18n.t("ai_settings.pull_started"), i18n.t("ai_settings.pull_error"));
        Callback::from(move |e: SubmitEvent| {
            e.prevent_default();
            let Some((server, key, _)) = account.clone().filter(|_| ready && !*busy) else { return };
            let (request, form, busy) = (request.clone(), form.clone(), busy.clone());
            let (started, failed) = (started.clone(), failed.clone());
            busy.set(true);
            spawn_local(async move {
                match call_ai_pull_model(&server, &Some(key), &request).await {
                    Ok(_) => {
                        say(started);
                        form.load(Pull { kind: request.kind, ..Default::default() });
                    }
                    Err(e) => say_failed(&failed, e),
                }
                busy.set(false);
            });
        })
    };
    let input = |label: &str, placeholder: &'static str, value: &str, set: fn(&mut Pull, String)| {
        field(i18n.t(label), None, None, html! {
            <input type="text" class="input" autocapitalize="none" {placeholder} value={value.to_string()} oninput={form.typed(set)} />
        })
    };
    html! {
        <>
            { heading(i18n.t("ai_settings.pull_model"), Some(i18n.t("ai_settings.pull_about")), html! {}) }
            <form class="st-form" {onsubmit}>
                { segments(&i18n.t("ai_settings.pull_model"),
                    &[("gguf", "Hugging Face".to_string()), ("whisper", "Whisper".to_string()), ("ollama", "Ollama".to_string())],
                    kind, form.set(|f, v| f.kind = v)) }
                <div class="pm-form-grid">
                    if kind == "gguf" {
                        { input("ai_settings.hf_repo", "bartowski/Qwen2.5-3B-Instruct-GGUF", &form.repo, |f, v| f.repo = v) }
                        { input("ai_settings.hf_filename", "Qwen2.5-3B-Instruct-Q4_K_M.gguf", &form.filename, |f, v| f.filename = v) }
                    } else {
                        { input("ai_settings.model_name", if kind == "whisper" { "small" } else { "qwen2.5:3b" }, &form.model, |f, v| f.model = v) }
                    }
                </div>
                <div>
                    <button type="submit" class="pm-btn pm-btn--sm" disabled={!ready || *busy}>
                        if *busy { <span class="pm-spinner"></span> } else { <i class="ph ph-download-simple"></i> }
                        { i18n.t("ai_settings.pull") }
                    </button>
                </div>
            </form>
        </>
    }
}

/// The running AI jobs, as they report progress.
#[function_component(Jobs)]
fn jobs() -> Html {
    let (i18n, _) = use_translation();
    let tasks = use_selector(|state: &NotificationState| {
        state.active_tasks.iter().flatten().filter(|t| JOBS.contains(&t.r#type.as_str())).cloned().collect::<Vec<_>>()
    });
    html! {
        <>
            { heading(i18n.t("ai_settings.queue"), tasks.is_empty().then(|| i18n.t("ai_settings.no_active_jobs")), html! {}) }
            <div class="st-list st-jobs">
                { for tasks.iter().map(|t| {
                    let kind = i18n.t(match t.r#type.as_str() {
                        "detect_ads" => "ai_settings.job_ads",
                        "pull_model" => "ai_settings.job_pull",
                        _ => "ai_settings.job_transcribe",
                    });
                    let percent = t.progress.round().clamp(0.0, 100.0) as i32;
                    let failed = t.status == "FAILED";
                    // What the job says it's doing, or why it failed.
                    let state = t.details.as_ref().and_then(|d| d.get("status_text").cloned()).unwrap_or_else(|| {
                        i18n.t(match t.status.as_str() {
                            "SUCCESS" => "ai_settings.done",
                            "FAILED" => "ai_settings.failed",
                            _ => "ai_settings.running",
                        })
                    });
                    html! {
                        <div class="st-item" key={t.task_id.clone()}>
                            <div class="st-item-text">
                                <div class="st-item-title">{ format!("{kind} {}", t.item_id.as_ref().unwrap_or(&t.task_id)) }</div>
                                <span class="st-item-about">{ state }</span>
                                if !failed { <div class="st-progress"><div style={format!("width:{percent}%")}></div></div> }
                            </div>
                            { if failed { chip(i18n.t("ai_settings.failed"), Tone::Bad) } else { chip(format!("{percent}%"), Tone::Plain) } }
                        </div>
                    }
                }) }
            </div>
        </>
    }
}
