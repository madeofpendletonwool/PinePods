// src/components/setting_components/new_podcast_settings.rs
//
// Options a podcast starts with when the user subscribes (#592). Podcasts they already have
// only change through "Apply to all", which asks first.

use crate::components::context::{AppState, NotificationState};
use crate::components::gen_funcs::format_error_message;
use crate::components::i18n::use_translation;
use crate::components::modal::ConfirmModal;
use crate::requests::setting_reqs::{
    call_apply_option_to_podcasts, call_get_new_podcast_defaults, call_set_new_podcast_default,
    NewPodcastDefaults,
};
use yew::prelude::*;
use yewdux::prelude::*;

/// Shown here, in order. Auto-queue has its toggle with the other queue settings.
const OPTIONS: [&str; 4] = ["auto_download", "notifications", "auto_play_next", "trim_silence"];

fn notify(error: Option<String>, info: Option<String>) {
    Dispatch::<NotificationState>::global().reduce_mut(|state| {
        if error.is_some() {
            state.error_message = error;
        }
        if info.is_some() {
            state.info_message = info;
        }
    });
}

#[function_component(NewPodcastSettings)]
pub fn new_podcast_settings() -> Html {
    let (i18n, _) = use_translation();
    let server_downloads = crate::components::server_downloads::use_server_downloads();
    let (state, _) = use_store::<AppState>();
    let auth = state.auth_details.as_ref().map(|ud| (ud.server_name.clone(), ud.api_key.clone()));
    let user_id = state.user_details.as_ref().map(|ud| ud.UserID);

    // None until the server has answered.
    let defaults = use_state(|| None::<NewPodcastDefaults>);
    let applying = use_state(|| None::<&'static str>);
    let busy = use_state(|| false);
    {
        let defaults = defaults.clone();
        use_effect_with((auth.clone(), user_id), move |(auth, user_id)| {
            if let (Some((server_name, api_key)), Some(user_id)) = (auth.clone(), *user_id) {
                wasm_bindgen_futures::spawn_local(async move {
                    if let Ok(loaded) = call_get_new_podcast_defaults(&server_name, &api_key, user_id).await {
                        defaults.set(Some(loaded));
                    }
                });
            }
            || ()
        });
    }

    let failed = i18n.t("new_podcast_settings.failed").to_string();
    let set = |option: &'static str| {
        let (defaults, auth, failed) = (defaults.clone(), auth.clone(), failed.clone());
        Callback::from(move |e: Event| {
            let enabled = e.target_unchecked_into::<web_sys::HtmlInputElement>().checked();
            let (Some(previous), Some((server_name, api_key)), Some(user_id)) =
                ((*defaults).clone(), auth.clone(), user_id)
            else {
                return;
            };
            let mut shown = previous.clone();
            shown.set(option, enabled);
            defaults.set(Some(shown));
            let (defaults, failed) = (defaults.clone(), failed.clone());
            wasm_bindgen_futures::spawn_local(async move {
                match call_set_new_podcast_default(&server_name, &api_key, user_id, option, enabled).await {
                    Ok(saved) => defaults.set(Some(saved)),
                    Err(e) => {
                        defaults.set(Some(previous));
                        notify(Some(format!("{failed}{}", format_error_message(&e.to_string()))), None);
                    }
                }
            });
        })
    };

    let confirm = (*applying).zip((*defaults).clone()).map(|(option, current)| {
        let enabled = current.get(option);
        let label = i18n.t(&format!("new_podcast_settings.{option}")).to_string();
        let message = i18n
            .t(if enabled { "new_podcast_settings.apply_on_message" } else { "new_podcast_settings.apply_off_message" })
            .replace("{option}", &label);
        let on_close = {
            let applying = applying.clone();
            Callback::from(move |_: ()| applying.set(None))
        };
        let on_confirm = {
            let (applying, busy, auth, failed) = (applying.clone(), busy.clone(), auth.clone(), failed.clone());
            let applied = i18n.t("new_podcast_settings.applied").to_string();
            Callback::from(move |_: ()| {
                let (Some((server_name, api_key)), Some(user_id)) = (auth.clone(), user_id) else { return };
                let (applying, busy, failed, applied) =
                    (applying.clone(), busy.clone(), failed.clone(), applied.clone());
                busy.set(true);
                wasm_bindgen_futures::spawn_local(async move {
                    match call_apply_option_to_podcasts(&server_name, &api_key, user_id, option, enabled).await {
                        Ok(updated) => notify(None, Some(applied.replace("{count}", &updated.to_string()))),
                        Err(e) => notify(Some(format!("{failed}{}", format_error_message(&e.to_string()))), None),
                    }
                    busy.set(false);
                    applying.set(None);
                });
            })
        };
        html! {
            <ConfirmModal
                title={i18n.t("new_podcast_settings.apply_title").to_string()}
                message={message}
                confirm_label={i18n.t("new_podcast_settings.apply").to_string()}
                busy={*busy}
                on_confirm={on_confirm}
                on_close={on_close}
            />
        }
    });

    html! {
        <>
            { for OPTIONS.iter().filter(|o| **o != "auto_download" || server_downloads).map(|&option| {
                let applying = applying.clone();
                html! {
                    <div class="settings-row" key={option}>
                        <div>
                            <div class="settings-row-label">{ i18n.t(&format!("new_podcast_settings.{option}")) }</div>
                            <div class="settings-row-desc">{ i18n.t(&format!("new_podcast_settings.{option}_description")) }</div>
                        </div>
                        <div class="settings-row-control" style="display:flex;align-items:center;gap:10px;">
                            <button
                                type="button"
                                class="btn btn-secondary"
                                style="padding:6px 12px;"
                                disabled={defaults.is_none()}
                                onclick={Callback::from(move |_: MouseEvent| applying.set(Some(option)))}
                            >
                                { i18n.t("new_podcast_settings.apply") }
                            </button>
                            <label class="toggle">
                                <input
                                    type="checkbox"
                                    id={format!("new-podcast-{option}")}
                                    disabled={defaults.is_none()}
                                    checked={defaults.as_ref().is_some_and(|d| d.get(option))}
                                    onchange={set(option)}
                                />
                                <span class="toggle-track"><span class="toggle-thumb"></span></span>
                            </label>
                        </div>
                    </div>
                }
            }) }
            { confirm.unwrap_or_default() }
        </>
    }
}
