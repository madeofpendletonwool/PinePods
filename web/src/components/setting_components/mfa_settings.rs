//! Settings: two-factor sign-in with an authenticator app.

use super::ui::{chip, row, say, say_failed, use_account, Tone};
use crate::components::i18n::use_translation;
use crate::components::modal::{ConfirmModal, CopyField, Modal, OtpInput};
use crate::components::safehtml::RawHtml;
use crate::requests::setting_reqs::{
    call_disable_mfa, call_generate_mfa_secret, call_mfa_settings, call_verify_temp_mfa,
};
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;

#[derive(Clone, PartialEq)]
enum Open {
    /// The QR code to scan, and the same key as text.
    Setup { qr: String, secret: String },
    TurnOff,
}

#[function_component(MFAOptions)]
pub fn mfa_options() -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let on = use_state(|| None::<bool>);
    let open = use_state(|| None::<Open>);
    let busy = use_state(|| false);
    let code = use_state(String::new);
    let wrong = use_state(|| false);

    {
        let (on, failed) = (on.clone(), i18n.t("mfa_settings.error_getting_mfa_status"));
        use_effect_with(account.clone(), move |account| {
            if let Some((server, key, user_id)) = account.clone() {
                spawn_local(async move {
                    match call_mfa_settings(server, key, user_id).await {
                        Ok(status) => on.set(Some(status)),
                        Err(e) => say_failed(&failed, e),
                    }
                });
            }
        });
    }

    let on_setup = {
        let (account, open, busy, code, wrong) = (account.clone(), open.clone(), busy.clone(), code.clone(), wrong.clone());
        let failed = i18n.t("mfa_settings.failed_to_generate_totp_secret");
        Callback::from(move |_: MouseEvent| {
            let Some((server, key, user_id)) = account.clone().filter(|_| !*busy) else { return };
            let (open, busy, failed) = (open.clone(), busy.clone(), failed.clone());
            code.set(String::new());
            wrong.set(false);
            busy.set(true);
            spawn_local(async move {
                match call_generate_mfa_secret(server, key, user_id).await {
                    Ok(made) => open.set(Some(Open::Setup { qr: made.qr_code_svg, secret: made.secret })),
                    Err(e) => say_failed(&failed, e),
                }
                busy.set(false);
            });
        })
    };
    let on_turn_off = {
        let (account, on, open, busy) = (account.clone(), on.clone(), open.clone(), busy.clone());
        let (done, failed) = (i18n.t("mfa_settings.turned_off"), i18n.t("mfa_settings.error_disabling_mfa"));
        Callback::from(move |_: ()| {
            let Some((server, key, user_id)) = account.clone() else { return };
            let (on, open, busy, done, failed) = (on.clone(), open.clone(), busy.clone(), done.clone(), failed.clone());
            busy.set(true);
            spawn_local(async move {
                match call_disable_mfa(&server, &key, user_id).await {
                    Ok(_) => {
                        on.set(Some(false));
                        say(done);
                    }
                    Err(e) => say_failed(&failed, e),
                }
                busy.set(false);
                open.set(None);
            });
        })
    };
    let on_verify = {
        let (on, open, busy, code, wrong) = (on.clone(), open.clone(), busy.clone(), code.clone(), wrong.clone());
        let (done, failed) = (i18n.t("mfa_settings.turned_on"), i18n.t("mfa_settings.failed_to_verify_mfa_code"));
        Callback::from(move |entered: String| {
            let Some((server, key, user_id)) = account.clone().filter(|_| !*busy && entered.len() == 6) else { return };
            let (on, open, busy, code, wrong) = (on.clone(), open.clone(), busy.clone(), code.clone(), wrong.clone());
            let (done, failed) = (done.clone(), failed.clone());
            busy.set(true);
            wrong.set(false);
            spawn_local(async move {
                match call_verify_temp_mfa(&server, &key, user_id, entered).await {
                    Ok(answer) if answer.verified => {
                        on.set(Some(true));
                        open.set(None);
                        say(done);
                    }
                    Ok(_) => {
                        code.set(String::new());
                        wrong.set(true);
                    }
                    Err(e) => say_failed(&failed, e),
                }
                busy.set(false);
            });
        })
    };
    let close = {
        let open = open.clone();
        Callback::from(move |_: ()| open.set(None))
    };

    let dialog = match (*open).clone() {
        None => html! {},
        Some(Open::TurnOff) => html! {
            <ConfirmModal title={i18n.t("mfa_settings.turn_off_title")}
                message={Some(AttrValue::from(i18n.t("mfa_settings.turn_off_message")))}
                confirm_label={i18n.t("mfa_settings.turn_off")} cancel_label={Some(AttrValue::from(i18n.t("common.cancel")))}
                icon={Some(AttrValue::Static("ph-shield-warning"))} danger=true busy={*busy}
                on_confirm={on_turn_off} on_close={close} />
        },
        Some(Open::Setup { qr, secret }) => {
            let on_code = {
                let (code, wrong) = (code.clone(), wrong.clone());
                Callback::from(move |value: String| {
                    wrong.set(false);
                    code.set(value);
                })
            };
            let on_button = {
                let (on_verify, code) = (on_verify.clone(), code.clone());
                Callback::from(move |_: MouseEvent| on_verify.emit((*code).clone()))
            };
            html! {
                <Modal title={i18n.t("mfa_settings.setup_mfa")} subtitle={Some(AttrValue::from(i18n.t("mfa_settings.setup_subtitle")))}
                    icon={Some(AttrValue::Static("ph-shield-check"))} on_close={close.clone()} dismissible={!*busy}
                    footer={html! {
                        <>
                            <button type="button" onclick={close.reform(|_: MouseEvent| ())} class="pm-btn pm-btn--ghost">{ i18n.t("common.cancel") }</button>
                            <button type="button" onclick={on_button} class="pm-btn pm-btn--primary" disabled={code.len() != 6 || *busy}>
                                if *busy { <span class="pm-spinner" aria-hidden="true"></span> } else { <i class="ph ph-check"></i> }
                                { i18n.t("mfa_settings.verify") }
                            </button>
                        </>
                    }}>
                    <div class="pm-steps">
                        <div class="pm-step">
                            <span class="pm-step-num">{"1"}</span>
                            <div class="pm-step-body">
                                <p class="pm-step-title">{ i18n.t("mfa_settings.step_scan") }</p>
                                <div class="pm-qr"><RawHtml html={qr} /></div>
                                <details class="pm-disclosure">
                                    <summary>{ i18n.t("mfa_settings.step_manual") }</summary>
                                    <CopyField value={secret} />
                                </details>
                            </div>
                        </div>
                        <div class="pm-step">
                            <span class="pm-step-num">{"2"}</span>
                            <div class="pm-step-body">
                                <p class="pm-step-title">{ i18n.t("mfa_settings.step_enter") }</p>
                                <OtpInput id={Some(AttrValue::Static("mfa-verify-code"))}
                                    label={Some(AttrValue::from(i18n.t("mfa_settings.verify_code")))}
                                    value={AttrValue::from((*code).clone())} on_change={on_code} on_complete={Some(on_verify)}
                                    error={*wrong} disabled={*busy} autofocus=true />
                                if *wrong {
                                    <p class="pm-error pm-error--center"><i class="ph ph-warning-circle"></i>{ i18n.t("mfa_settings.code_wrong") }</p>
                                }
                            </div>
                        </div>
                    </div>
                </Modal>
            }
        }
    };

    let control = match *on {
        None => html! { <i class="ph ph-spinner animate-spin"></i> },
        Some(true) => {
            let onclick = Callback::from(move |_: MouseEvent| open.set(Some(Open::TurnOff)));
            html! {
                <>
                    { chip(i18n.t("mfa_settings.is_on"), Tone::Good) }
                    <button type="button" class="pm-btn pm-btn--sm" {onclick}>{ i18n.t("mfa_settings.turn_off") }</button>
                </>
            }
        }
        Some(false) => html! {
            <button type="button" class="pm-btn pm-btn--sm" onclick={on_setup} disabled={*busy}>{ i18n.t("mfa_settings.set_up") }</button>
        },
    };
    html! {
        <>
            { dialog }
            { row(i18n.t("mfa_settings.app_label"), Some(i18n.t("mfa_settings.about")), control) }
        </>
    }
}
