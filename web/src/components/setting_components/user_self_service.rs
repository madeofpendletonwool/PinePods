//! Settings: whether people can create their own account from the login page.

use super::ui::{say_failed, switch_row, use_account};
use crate::components::i18n::use_translation;
use crate::requests::setting_reqs::{call_enable_disable_self_service, call_self_service_status};
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;

#[function_component(SelfServiceSettings)]
pub fn self_service_settings() -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let on = use_state(|| None::<bool>);
    let busy = use_state(|| false);

    {
        let on = on.clone();
        use_effect_with(account.clone(), move |account| {
            if let Some((server, key, _)) = account.clone() {
                spawn_local(async move {
                    match call_self_service_status(server, key).await {
                        Ok(status) => on.set(Some(status)),
                        Err(e) => log::error!("Error getting self service status: {e}"),
                    }
                });
            }
        });
    }
    let onchange = {
        let (on, busy, failed) = (on.clone(), busy.clone(), i18n.t("user_self_service.change_failed"));
        Callback::from(move |wanted: bool| {
            let Some((server, key, _)) = account.clone() else { return };
            let (on, busy, failed) = (on.clone(), busy.clone(), failed.clone());
            on.set(Some(wanted));
            busy.set(true);
            spawn_local(async move {
                if let Err(e) = call_enable_disable_self_service(server, key).await {
                    on.set(Some(!wanted));
                    say_failed(&failed, e);
                }
                busy.set(false);
            });
        })
    };
    switch_row(i18n.t("user_self_service.enable_user_self_service"), Some(i18n.t("user_self_service.about")),
        *on == Some(true), *busy || on.is_none(), onchange)
}
