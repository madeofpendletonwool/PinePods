//! Settings: API keys. Admins see everyone's.

use super::ui::{
    add_button, chip, empty, icon_button, item, lead_icon, loading, say, say_failed, toolbar, use_account, Tone,
};
use crate::components::clips::date_text;
use crate::components::i18n::use_translation;
use crate::components::modal::{ConfirmModal, CopyField, Modal};
use crate::requests::setting_reqs::{
    call_create_api_key, call_delete_api_key, call_get_api_info, APIInfo, DeleteAPIRequest,
};
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;

/// The account the server runs its own jobs with.
const SERVER_USER: i32 = 1;

/// A server timestamp as a date here, or as sent if it can't be read.
pub fn date_of(timestamp: &str) -> String {
    let iso = timestamp.trim().replacen(' ', "T", 1).replace(" UTC", "Z");
    let seconds = js_sys::Date::parse(&iso) / 1000.0;
    if seconds.is_finite() { date_text(seconds as i64) } else { timestamp.to_string() }
}

#[derive(Clone, PartialEq)]
enum Open {
    Created(String),
    Delete(i32),
}

#[function_component(APIKeys)]
pub fn api_keys() -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let keys = use_state(|| None::<Vec<APIInfo>>);
    let open = use_state(|| None::<Open>);
    let busy = use_state(|| false);
    let reload = use_state(|| 0u32);

    {
        let (keys, failed) = (keys.clone(), i18n.t("api_keys.error_getting_api_info"));
        use_effect_with((account.clone(), *reload), move |(account, _)| {
            if let Some((server, key, user_id)) = account.clone() {
                spawn_local(async move {
                    match call_get_api_info(server, user_id, key).await {
                        Ok(found) => keys.set(Some(found.api_info)),
                        Err(e) => {
                            say_failed(&failed, e);
                            keys.set(Some(Vec::new()));
                        }
                    }
                });
            }
        });
    }

    let on_create = {
        let (account, open, busy, reload) = (account.clone(), open.clone(), busy.clone(), reload.clone());
        let failed = i18n.t("api_keys.create_failed");
        Callback::from(move |_: MouseEvent| {
            let Some((server, key, user_id)) = account.clone().filter(|_| !*busy) else { return };
            let (open, busy, reload, failed) = (open.clone(), busy.clone(), reload.clone(), failed.clone());
            busy.set(true);
            spawn_local(async move {
                match call_create_api_key(&server, user_id, &key).await {
                    Ok(created) => {
                        open.set(Some(Open::Created(created.api_key)));
                        reload.set(*reload + 1);
                    }
                    Err(e) => say_failed(&failed, e),
                }
                busy.set(false);
            });
        })
    };
    let on_delete = {
        let (account, open, busy, reload) = (account.clone(), open.clone(), busy.clone(), reload.clone());
        let (done, failed) = (i18n.t("api_keys.api_key_deleted_successfully"), i18n.t("api_keys.error_deleting_api_key"));
        Callback::from(move |id: i32| {
            let Some((server, key, user_id)) = account.clone() else { return };
            let (open, busy, reload, done, failed) = (open.clone(), busy.clone(), reload.clone(), done.clone(), failed.clone());
            busy.set(true);
            spawn_local(async move {
                let request = DeleteAPIRequest { api_id: id.to_string(), user_id: user_id.to_string() };
                match call_delete_api_key(&server, request, &key).await {
                    Ok(_) => say(done),
                    Err(e) => say_failed(&failed, e),
                }
                busy.set(false);
                open.set(None);
                reload.set(*reload + 1);
            });
        })
    };
    let close = {
        let open = open.clone();
        Callback::from(move |_: ()| open.set(None))
    };

    let own_ending: Option<(i32, String)> = account.as_ref().map(|(_, key, user_id)| {
        let skip = key.chars().count().saturating_sub(4);
        (*user_id, key.chars().skip(skip).collect())
    });
    let is_own = |k: &APIInfo| own_ending.as_ref().is_some_and(|(id, ending)| *id == k.userid && *ending == k.lastfourdigits);
    let dialog = match (*open).clone() {
        None => html! {},
        Some(Open::Created(key)) => html! {
            <Modal title={i18n.t("api_keys.new_api_key_created")} icon={Some(AttrValue::Static("ph-key"))} on_close={close.clone()}
                footer={html! {
                    <button type="button" class="pm-btn pm-btn--primary" onclick={close.reform(|_: MouseEvent| ())}>{ i18n.t("api_keys.ok") }</button>
                }}>
                <p class="pm-text">{ i18n.t("api_keys.api_key_save_instructions") }</p>
                <CopyField value={key} />
            </Modal>
        },
        Some(Open::Delete(id)) => {
            let message = i18n.t("api_keys.delete_api_key_confirmation");
            html! {
                <ConfirmModal title={i18n.t("api_keys.delete_api_key")} message={Some(AttrValue::from(message))}
                    confirm_label={i18n.t("api_keys.delete")} cancel_label={Some(AttrValue::from(i18n.t("api_keys.cancel")))}
                    icon={Some(AttrValue::Static("ph-trash"))} danger=true busy={*busy}
                    on_confirm={on_delete.reform(move |_| id)} on_close={close} />
            }
        }
    };

    let entry = |k: &APIInfo| {
        let id = k.apikeyid;
        // The server refuses to delete either of these.
        let actions = if k.userid == SERVER_USER || is_own(k) {
            html! {}
        } else {
            let open = open.clone();
            icon_button("ph-trash", i18n.t("api_keys.delete_api_key"), false,
                Callback::from(move |_: MouseEvent| open.set(Some(Open::Delete(id)))))
        };
        item(
            lead_icon("ph-key"),
            html! {
                <>
                    <span class="st-mono">{ format!("•••• {}", k.lastfourdigits) }</span>
                    if k.userid == SERVER_USER {
                        { chip(i18n.t("api_keys.server_key"), Tone::Plain) }
                    } else if is_own(k) {
                        { chip(i18n.t("api_keys.this_browser"), Tone::Good) }
                    }
                </>
            },
            html! { { format!("{} · {}", k.username, i18n.t("api_keys.created_on").replace("{date}", &date_of(&k.created))) } },
            actions,
        )
    };
    html! {
        <>
            { dialog }
            { toolbar(i18n.t("api_keys.about"), add_button(i18n.t("api_keys.create"), on_create)) }
            { match &*keys {
                None => loading(),
                Some(keys) if keys.is_empty() => empty("ph-key", i18n.t("api_keys.none")),
                Some(keys) => html! { <div class="st-list">{ for keys.iter().map(entry) }</div> },
            } }
        </>
    }
}
