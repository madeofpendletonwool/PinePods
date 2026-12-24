// src/components/setting_components/keep_latest_settings.rs
//
// How many automatic downloads the server keeps per podcast (#655): the user's default, and a
// podcast's own number. 0 keeps all of them.

use crate::components::context::{AppState, NotificationState};
use crate::components::gen_funcs::format_error_message;
use crate::components::i18n::use_translation;
use crate::components::modal::label_text;
use crate::requests::pod_req::{
    call_get_keep_latest_downloads, call_set_keep_latest_downloads_user, call_set_podcast_keep_latest_downloads,
};
use web_sys::HtmlInputElement;
use yew::prelude::*;
use yewdux::prelude::*;

pub const MAX_KEEP_LATEST: i32 = 1000;

/// What was typed as a number the server accepts; None when it isn't a number.
pub fn parse_keep_latest(value: &str) -> Option<i32> {
    value.trim().parse::<i64>().ok().map(|n| n.clamp(0, MAX_KEEP_LATEST as i64) as i32)
}

#[derive(Properties, PartialEq)]
pub struct KeepLatestProps {
    /// None for the user's default.
    #[prop_or_default]
    pub podcast_id: Option<i32>,
}

#[function_component(KeepLatestDownloads)]
pub fn keep_latest_downloads(props: &KeepLatestProps) -> Html {
    let (i18n, _) = use_translation();
    let (state, _) = use_store::<AppState>();
    let auth = state.auth_details.as_ref().map(|ud| (ud.server_name.clone(), ud.api_key.clone()));
    let user_id = state.user_details.as_ref().map(|ud| ud.UserID);
    let podcast_id = props.podcast_id;

    let input = use_state(|| "0".to_string());
    let customized = use_state(|| false);
    let loading = use_state(|| true);
    // Bumped after a save, to show what the server now has.
    let saved = use_state(|| 0u32);
    {
        let (input, customized, loading) = (input.clone(), customized.clone(), loading.clone());
        use_effect_with((auth.clone(), user_id, podcast_id, *saved), move |(auth, user_id, podcast_id, _)| {
            if let (Some((server_name, api_key)), Some(user_id)) = (auth.clone(), *user_id) {
                let podcast_id = *podcast_id;
                wasm_bindgen_futures::spawn_local(async move {
                    if let Ok((count, custom)) =
                        call_get_keep_latest_downloads(&server_name, &api_key, user_id, podcast_id).await
                    {
                        input.set(count.to_string());
                        customized.set(custom);
                        loading.set(false);
                    }
                });
            }
            || ()
        });
    }

    let oninput = {
        let input = input.clone();
        Callback::from(move |e: InputEvent| input.set(e.target_unchecked_into::<HtmlInputElement>().value()))
    };
    // None goes back to the user's default.
    let save = {
        let saved = saved.clone();
        let updated = i18n.t("keep_latest.updated").to_string();
        let failed = i18n.t("keep_latest.failed").to_string();
        Callback::from(move |count: Option<i32>| {
            let (Some((server_name, api_key)), Some(user_id)) = (auth.clone(), user_id) else { return };
            let (saved, updated, failed) = (saved.clone(), updated.clone(), failed.clone());
            wasm_bindgen_futures::spawn_local(async move {
                let result = match podcast_id {
                    Some(id) => {
                        call_set_podcast_keep_latest_downloads(&server_name, &api_key, user_id, id, count).await
                    }
                    None => {
                        call_set_keep_latest_downloads_user(&server_name, &api_key, user_id, count.unwrap_or(0)).await
                    }
                };
                Dispatch::<NotificationState>::global().reduce_mut(|state| match &result {
                    Ok(()) => state.info_message = Some(updated),
                    Err(e) => state.error_message = Some(format!("{failed}{}", format_error_message(&e.to_string()))),
                });
                if result.is_ok() {
                    saved.set(*saved + 1);
                }
            });
        })
    };
    let count = parse_keep_latest(&input);
    let on_save = {
        let save = save.clone();
        Callback::from(move |e: MouseEvent| {
            e.prevent_default();
            if let Some(count) = count {
                save.emit(Some(count));
            }
        })
    };
    let on_reset = Callback::from(move |e: MouseEvent| {
        e.prevent_default();
        save.emit(None);
    });
    let disabled = *loading || count.is_none();
    let max = MAX_KEEP_LATEST.to_string();

    if podcast_id.is_none() {
        return html! {
            <div class="settings-row">
                <div>
                    <div class="settings-row-label">{ i18n.t("keep_latest.label") }</div>
                    <div class="settings-row-desc">{ i18n.t("keep_latest.description") }</div>
                </div>
                <div class="settings-row-control" style="display:flex;align-items:center;gap:6px;">
                    <input type="number" id="keep-latest-default" value={(*input).clone()} {oninput} class="input"
                        style="width:72px;" min="0" {max} step="1" disabled={*loading} />
                    <span style="font-size:12px;color:var(--text-secondary-color);">{ i18n.t("keep_latest.unit") }</span>
                    <button class="btn btn-secondary" style="padding:6px 12px;" onclick={on_save} {disabled}>
                        <i class="ph ph-floppy-disk"></i>
                        <span>{ i18n.t("common.save") }</span>
                    </button>
                </div>
            </div>
        };
    }
    html! {
        <div class="pm-setting pm-setting--stack">
            <div class="pm-setting-text">
                <label class="pm-setting-title" for="keep-latest">
                    { label_text(&i18n.t("keep_latest.podcast_label")) }
                    if *customized {
                        <span class="pm-chip is-custom"><i class="ph ph-pencil-simple"></i>{ i18n.t("episodes_layout.auto_delete_custom_badge") }</span>
                    } else {
                        <span class="pm-chip"><i class="ph ph-globe"></i>{ i18n.t("episodes_layout.auto_delete_global_badge") }</span>
                    }
                </label>
                <span class="pm-setting-desc">{ i18n.t("keep_latest.podcast_description") }</span>
            </div>
            <div class="pm-inline">
                <input type="number" id="keep-latest" value={(*input).clone()} {oninput} class="input pm-input-num"
                    min="0" {max} step="1" disabled={*loading} />
                <span class="pm-unit">{ i18n.t("keep_latest.unit") }</span>
                <button type="button" class="pm-btn pm-btn--sm pm-btn--primary" onclick={on_save} {disabled}>{ i18n.t("episodes_layout.save") }</button>
                <button type="button" class="pm-btn pm-btn--sm pm-btn--ghost" onclick={on_reset} disabled={*loading}>{ i18n.t("episodes_layout.reset") }</button>
            </div>
        </div>
    }
}
