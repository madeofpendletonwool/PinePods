//! Settings: skip SponsorBlock segments in YouTube videos, and which categories.

use crate::components::context::NotificationState;
use crate::components::i18n::use_translation;
use crate::components::labels::{creds, use_signed_in};
use crate::requests::notify::toast_error;
use crate::requests::setting_reqs::{
    call_get_sponsorblock_settings, call_update_sponsorblock_settings, SponsorBlockSettings as Settings,
};
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;
use yewdux::prelude::*;

/// Each category with its name and description keys.
const CATEGORIES: &[(&str, &str, &str)] = &[
    ("sponsor", "sponsorblock.sponsor", "sponsorblock.sponsor_description"),
    ("selfpromo", "sponsorblock.selfpromo", "sponsorblock.selfpromo_description"),
    ("interaction", "sponsorblock.interaction", "sponsorblock.interaction_description"),
    ("intro", "sponsorblock.intro", "sponsorblock.intro_description"),
    ("outro", "sponsorblock.outro", "sponsorblock.outro_description"),
    ("preview", "sponsorblock.preview", "sponsorblock.preview_description"),
    ("hook", "sponsorblock.hook", "sponsorblock.hook_description"),
    ("filler", "sponsorblock.filler", "sponsorblock.filler_description"),
    ("music_offtopic", "sponsorblock.music_offtopic", "sponsorblock.music_offtopic_description"),
];

fn toggle_row(label: &str, description: &str, checked: bool, disabled: bool, onchange: Callback<Event>) -> Html {
    html! {
        <div class="settings-row">
            <div>
                <div class="settings-row-label">{ label }</div>
                <div class="settings-row-desc">{ description }</div>
            </div>
            <div class="settings-row-control">
                <label class="toggle">
                    <input type="checkbox" aria-label={label.to_string()} {checked} {disabled} {onchange} />
                    <span class="toggle-track"><span class="toggle-thumb"></span></span>
                </label>
            </div>
        </div>
    }
}

/// Nothing until the server answers, so an older server without SponsorBlock shows no setting.
#[function_component(SponsorBlockSettings)]
pub fn sponsorblock_settings() -> Html {
    let (i18n, _) = use_translation();
    let settings = use_state(|| None::<Settings>);

    let signed_in = use_signed_in();
    {
        let settings = settings.clone();
        use_effect_with(signed_in, move |_| {
            if let Some((server, api_key, user_id)) = creds() {
                spawn_local(async move {
                    if let Ok(s) = call_get_sponsorblock_settings(&server, &api_key, user_id).await {
                        settings.set(Some(s));
                    }
                });
            }
            || ()
        });
    }

    let Some(current) = (*settings).clone() else { return html! {} };

    let save = {
        let settings = settings.clone();
        let failed = i18n.t("sponsorblock.failed_to_save").to_string();
        move |wanted: Settings| {
            let Some((server, api_key, user_id)) = creds() else { return };
            let previous = (*settings).clone();
            settings.set(Some(wanted.clone()));
            let (settings, failed) = (settings.clone(), failed.clone());
            spawn_local(async move {
                match call_update_sponsorblock_settings(&server, &api_key, user_id, &wanted).await {
                    Ok(stored) => settings.set(Some(stored)),
                    Err(e) => {
                        settings.set(previous);
                        toast_error(&Dispatch::<NotificationState>::global(), format!("{failed}{e}"));
                    }
                }
            });
        }
    };

    let description = if current.available { "sponsorblock.description" } else { "sponsorblock.unavailable" };
    let on_enabled = {
        let (save, current) = (save.clone(), current.clone());
        Callback::from(move |_: Event| save(Settings { enabled: !current.enabled, ..current.clone() }))
    };
    let on = current.available && current.enabled;

    html! {
        <>
            { toggle_row(&i18n.t("sponsorblock.title"), &i18n.t(description), on, !current.available, on_enabled) }
            if on {
                { for CATEGORIES.iter().map(|(category, name, about)| {
                    let checked = current.categories.iter().any(|c| c == category);
                    let onchange = {
                        let (save, current) = (save.clone(), current.clone());
                        Callback::from(move |_: Event| {
                            let mut wanted = current.clone();
                            if checked {
                                wanted.categories.retain(|c| c != category);
                            } else {
                                wanted.categories.push(category.to_string());
                            }
                            save(wanted);
                        })
                    };
                    toggle_row(&i18n.t(name), &i18n.t(about), checked, false, onchange)
                }) }
            }
        </>
    }
}
