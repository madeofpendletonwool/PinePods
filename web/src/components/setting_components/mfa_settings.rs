use crate::components::context::{AppState, NotificationState};
use crate::components::gen_funcs::format_error_message;
use crate::components::safehtml::SafeHtml;
use crate::requests::setting_reqs::{
    call_disable_mfa, call_generate_mfa_secret, call_mfa_settings, call_verify_temp_mfa,
};
use std::borrow::Borrow;
use yew::platform::spawn_local;
use yew::prelude::*;
use yewdux::prelude::*;
use crate::components::i18n::use_translation;
use crate::components::modal::{CopyField, Modal, OtpInput};

#[function_component(MFAOptions)]
pub fn mfa_options() -> Html {
    let (i18n, _) = use_translation();
    let (state, _dispatch) = use_store::<AppState>();
    let api_key = state.auth_details.as_ref().map(|ud| ud.api_key.clone());
    let user_id = state.user_details.as_ref().map(|ud| ud.UserID.clone());
    let server_name = state.auth_details.as_ref().map(|ud| ud.server_name.clone());
    let mfa_status = use_state(|| false);
    let code = use_state(|| "".to_string());

    // Capture i18n strings before they get moved
    let i18n_error_getting_mfa_status = i18n.t("mfa_settings.error_getting_mfa_status").to_string();
    let i18n_failed_to_verify_mfa_code = i18n.t("mfa_settings.failed_to_verify_mfa_code").to_string();
    let i18n_error_disabling_mfa = i18n.t("mfa_settings.error_disabling_mfa").to_string();
    let i18n_failed_to_generate_totp_secret = i18n.t("mfa_settings.failed_to_generate_totp_secret").to_string();
    let i18n_setup_mfa = i18n.t("mfa_settings.setup_mfa").to_string();
    let i18n_verify_code = i18n.t("mfa_settings.verify_code").to_string();
    let i18n_verify = i18n.t("mfa_settings.verify").to_string();
    let i18n_close = i18n.t("common.cancel").to_string();
    let i18n_enable_mfa = i18n.t("mfa_settings.enable_mfa").to_string();

    let effect_user_id = user_id.clone();
    let effect_api_key = api_key.clone();
    let effect_server_name = server_name.clone();
    let _dispatch_effect = _dispatch.clone();
    {
        let mfa_status = mfa_status.clone();
        let i18n_error_getting_mfa_status_clone1 = i18n_error_getting_mfa_status.clone();
        use_effect_with(
            (effect_api_key.clone(), effect_server_name.clone()),
            move |(_api_key, _server_name)| {
                let mfa_status = mfa_status.clone();
                let api_key = effect_api_key.clone();
                let server_name = effect_server_name.clone();
                let user_id = effect_user_id.clone();
                let i18n_error_getting_mfa_status = i18n_error_getting_mfa_status_clone1.clone();
                let future = async move {
                    if let (Some(api_key), Some(server_name)) = (api_key, server_name) {
                        let response =
                            call_mfa_settings(server_name, api_key.unwrap(), user_id.unwrap())
                                .await;
                        match response {
                            Ok(mfa_settings_response) => {
                                mfa_status.set(mfa_settings_response);
                            }
                            Err(e) => {
                                let formatted_error = format_error_message(&e.to_string());
                                Dispatch::<NotificationState>::global().reduce_mut(|audio_state| {
                                    audio_state.error_message = Option::from(format!(
                                        "{}{}",
                                        i18n_error_getting_mfa_status.clone(),
                                        formatted_error
                                    ))
                                });
                            }
                        }
                    }
                };
                spawn_local(future);
                // Return cleanup function
                || {}
            },
        );
    }
    let _dispatch_refresh = _dispatch.clone();
    // Re-fetch MFA status after setup is complete
    {
        let mfa_status = mfa_status.clone();
        let api_key = api_key.clone();
        let server_name = server_name.clone();
        let user_id = user_id.clone();
        let i18n_error_getting_mfa_status_clone2 = i18n_error_getting_mfa_status.clone();

        use_effect_with(mfa_status.clone(), move |_| {
            let mfa_status = mfa_status.clone();
            let api_key = api_key.clone();
            let server_name = server_name.clone();
            let user_id = user_id.clone();

            let i18n_error_getting_mfa_status = i18n_error_getting_mfa_status_clone2.clone();
            wasm_bindgen_futures::spawn_local(async move {
                if let (Some(api_key), Some(server_name)) = (api_key, server_name) {
                    match call_mfa_settings(server_name, api_key.unwrap(), user_id.unwrap()).await {
                        Ok(mfa_settings_response) => {
                            mfa_status.set(mfa_settings_response);
                        }
                        Err(e) => {
                            let formatted_error = format_error_message(&e.to_string());
                            Dispatch::<NotificationState>::global().reduce_mut(|audio_state| {
                                audio_state.error_message = Option::from(format!(
                                    "{}{}",
                                    i18n_error_getting_mfa_status.clone(),
                                    formatted_error
                                ))
                            });
                        }
                    }
                }
            });

            || ()
        });
    }
    // let html_self_service = self_service_status.clone();
    let loading = use_state(|| false);

    // Define the state of the application
    #[derive(Clone, PartialEq)]
    enum PageState {
        Hidden,
        Setup,
    }

    // Define the initial state
    let page_state = use_state(|| PageState::Hidden);
    let mfa_code = use_state(|| String::new());
    let mfa_secret = use_state(|| String::new());

    // Define the function to close the modal
    let verifying = use_state(|| false);
    let code_error = use_state(|| false);
    let close_modal = {
        let page_state = page_state.clone();
        let code = code.clone();
        Callback::from(move |_: ()| {
            code.set(String::new());
            page_state.set(PageState::Hidden);
        })
    };

    let open_setup_modal = {
        let mfa_code = mfa_code.clone();
        let page_state = page_state.clone();
        let mfa_secret = mfa_secret.clone();
        let server_name = server_name.clone(); // Replace with actual server name
        let api_key = api_key.clone(); // Replace with actual API key
        let user_id = user_id.clone(); // Replace with actual user ID
        let mfa_status = mfa_status.clone();
        let i18n_error_disabling_mfa = i18n_error_disabling_mfa.clone();
        let i18n_failed_to_generate_totp_secret = i18n_failed_to_generate_totp_secret.clone();

        Callback::from(move |_| {
            let i18n_error_disabling_mfa = i18n_error_disabling_mfa.clone();
            let i18n_failed_to_generate_totp_secret = i18n_failed_to_generate_totp_secret.clone();
            let mfa_code = mfa_code.clone();
            let page_state = page_state.clone();
            let mfa_secret = mfa_secret.clone();
            let server_name = server_name.clone();
            let api_key = api_key.clone();
            let user_id = user_id;
            let mfa_status = mfa_status.clone();

            // Now call the API to generate the TOTP secret
            wasm_bindgen_futures::spawn_local(async move {
                match call_generate_mfa_secret(
                    server_name.clone().unwrap(),
                    api_key.clone().unwrap().unwrap(),
                    user_id.clone().unwrap(),
                )
                .await
                {
                    Ok(response) => {
                        if *mfa_status {
                            let result = call_disable_mfa(
                                &server_name.unwrap(),
                                &api_key.unwrap().unwrap(),
                                user_id.unwrap(),
                            )
                            .await;

                            match result {
                                Ok(_) => {
                                    // Handle success
                                    page_state.set(PageState::Hidden); // Hide the modal
                                    mfa_status.set(false);
                                }
                                Err(e) => {
                                    // Handle error
                                    log::error!("{}{:?}", i18n_error_disabling_mfa, e);
                                }
                            }
                        } else {
                            mfa_secret.set(response.secret);
                            mfa_code.set(response.qr_code_svg); // Directly use the SVG QR code
                            page_state.set(PageState::Setup); // Move to the setup page state
                        }
                    }
                    Err(e) => {
                        log::error!("{}{}", i18n_failed_to_generate_totp_secret, e);
                        // Handle error appropriately
                    }
                }
            });
        })
    };

    let verify_code = {
        let page_state = page_state.clone();
        let api_key = api_key.clone();
        let user_id = state.user_details.as_ref().map(|ud| ud.UserID.clone());
        let server_name = server_name.clone();
        let code = code.clone();
        let verifying = verifying.clone();
        let code_error = code_error.clone();
        let mfa_status_update = mfa_status.clone();
        let i18n_failed_to_verify_mfa_code = i18n_failed_to_verify_mfa_code.clone();

        Callback::from(move |entered: String| {
            if *verifying || entered.len() != 6 {
                return;
            }
            let i18n_failed_to_verify_mfa_code = i18n_failed_to_verify_mfa_code.clone();
            let api_key = api_key.clone();
            let user_id = user_id.clone();
            let server_name = server_name.clone();
            let page_state = page_state.clone();
            let code = code.clone();
            let verifying = verifying.clone();
            let code_error = code_error.clone();
            let mfa_status_update = mfa_status_update.clone();
            verifying.set(true);
            code_error.set(false);

            wasm_bindgen_futures::spawn_local(async move {
                let result = call_verify_temp_mfa(
                    &server_name.unwrap(),
                    &api_key.unwrap().unwrap(),
                    user_id.unwrap(),
                    entered,
                )
                .await;
                verifying.set(false);
                match result {
                    Ok(response) if response.verified => {
                        code.set(String::new());
                        page_state.set(PageState::Hidden);
                        mfa_status_update.set(true);
                    }
                    Ok(_) => {
                        code.set(String::new());
                        code_error.set(true);
                    }
                    Err(e) => {
                        let formatted_error = format_error_message(&e.to_string());
                        Dispatch::<NotificationState>::global().reduce_mut(|audio_state| {
                            audio_state.error_message = Option::from(format!(
                                "{}{}",
                                i18n_failed_to_verify_mfa_code,
                                formatted_error
                            ))
                        });
                    }
                }
            });
        })
    };

    let on_code_change = {
        let code = code.clone();
        let code_error = code_error.clone();
        Callback::from(move |value: String| {
            code_error.set(false);
            code.set(value);
        })
    };
    let on_verify_click = {
        let verify_code = verify_code.clone();
        let code = code.clone();
        Callback::from(move |_: MouseEvent| verify_code.emit((*code).clone()))
    };
    let on_cancel_click = {
        let close_modal = close_modal.clone();
        Callback::from(move |_: MouseEvent| close_modal.emit(()))
    };
    let qr_code_svg = (*mfa_code).clone();
    let setup_mfa_modal = html! {
        <Modal
            title={i18n_setup_mfa.clone()}
            subtitle={Some(AttrValue::from(i18n.t("mfa_settings.setup_subtitle")))}
            icon={Some(AttrValue::Static("ph-shield-check"))}
            on_close={close_modal.clone()}
            dismissible={!*verifying}
            footer={html! {
                <>
                    <button type="button" onclick={on_cancel_click} class="pm-btn pm-btn--ghost">{&i18n_close}</button>
                    <button type="button" onclick={on_verify_click} class="pm-btn pm-btn--primary"
                        disabled={code.len() != 6 || *verifying}>
                        if *verifying {
                            <span class="pm-spinner" aria-hidden="true"></span>
                        } else {
                            <i class="ph ph-check"></i>
                        }
                        {&i18n_verify}
                    </button>
                </>
            }}
        >
            <div class="pm-steps">
                <div class="pm-step">
                    <span class="pm-step-num">{"1"}</span>
                    <div class="pm-step-body">
                        <p class="pm-step-title">{i18n.t("mfa_settings.step_scan")}</p>
                        <div class="pm-qr"><SafeHtml html={qr_code_svg} /></div>
                        <details class="pm-disclosure">
                            <summary>{i18n.t("mfa_settings.step_manual")}</summary>
                            <CopyField value={(*mfa_secret).clone()} />
                        </details>
                    </div>
                </div>
                <div class="pm-step">
                    <span class="pm-step-num">{"2"}</span>
                    <div class="pm-step-body">
                        <p class="pm-step-title">{i18n.t("mfa_settings.step_enter")}</p>
                        <OtpInput
                            id={Some(AttrValue::Static("mfa-verify-code"))}
                            label={Some(AttrValue::from(i18n_verify_code.clone()))}
                            value={AttrValue::from((*code).clone())}
                            on_change={on_code_change}
                            on_complete={Some(verify_code.clone())}
                            error={*code_error}
                            disabled={*verifying}
                            autofocus=true
                        />
                        if *code_error {
                            <p class="pm-error pm-error--center"><i class="ph ph-warning-circle"></i>{i18n.t("mfa_settings.code_wrong")}</p>
                        }
                    </div>
                </div>
            </div>
        </Modal>
    };

    html! {
        <>
        {
            match *page_state {
            PageState::Setup => setup_mfa_modal,
            _ => html! {},
            }
        }
        <div class="settings-row">
            <div>
                <div class="settings-row-label">{&i18n_enable_mfa}</div>
            </div>
            <div class="settings-row-control">
                <label class="toggle">
                    <input type="checkbox" disabled={**loading.borrow()} checked={**mfa_status.borrow()} onclick={open_setup_modal.clone()} />
                    <span class="toggle-track"><span class="toggle-thumb"></span></span>
                </label>
            </div>
        </div>
        </>
    }
}
