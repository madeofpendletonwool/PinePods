//! Settings: the mail server that sends password resets and notices, for admins.

use super::ui::{
    chip, field, heading, loading, save_bar, say, say_failed, segments, switch_row, use_account, use_form, Form, Tone,
};
use crate::components::context::AppState;
use crate::components::gen_funcs::validate_email;
use crate::components::i18n::use_translation;
use crate::requests::setting_reqs::{
    call_get_email_settings, call_save_email_settings, call_send_test_email, EmailSettings as Settings,
    EmailSettingsResponse, TestEmailSettings,
};
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;
use yewdux::prelude::*;

/// What common providers need: name, server, port and encryption.
const PROVIDERS: &[(&str, &str, &str, &str)] = &[
    ("Gmail", "smtp.gmail.com", "587", "StartTLS"),
    ("Outlook", "smtp.office365.com", "587", "StartTLS"),
    ("Yahoo", "smtp.mail.yahoo.com", "587", "StartTLS"),
];

/// The usual port of each encryption.
const PORTS: &[(&str, &str)] = &[("none", "25"), ("SSL/TLS", "465"), ("StartTLS", "587")];

#[derive(Clone, PartialEq, Default)]
struct Mail {
    server: String,
    port: String,
    from: String,
    encryption: String,
    auth: bool,
    username: String,
    /// Never sent by the server; blank keeps the saved one.
    password: String,
}

impl From<EmailSettingsResponse> for Mail {
    fn from(s: EmailSettingsResponse) -> Self {
        // A new server has placeholders such as "default_server" until something is saved.
        let given = |value: String| if value.starts_with("default_") { String::new() } else { value };
        let server = given(s.ServerName);
        let encryption = given(s.Encryption);
        Mail {
            port: if server.is_empty() { "587".to_string() } else { s.ServerPort.to_string() },
            encryption: if encryption.is_empty() { "StartTLS".to_string() } else { encryption },
            auth: server.is_empty() || s.AuthRequired != 0,
            from: given(s.FromEmail),
            username: given(s.Username),
            password: String::new(),
            server,
        }
    }
}

#[function_component(EmailSettings)]
pub fn email_settings() -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let own_email = use_selector(|s: &AppState| s.user_details.as_ref().and_then(|u| u.Email.clone()).unwrap_or_default());
    let form: Form<Mail> = use_form();
    let saving = use_state(|| false);
    let testing = use_state(|| false);
    // What is missing shows once saving or testing was tried.
    let tried = use_state(|| false);
    // None until typed, and then the test goes to the admin's own address.
    let to = use_state(|| None::<String>);
    let reload = use_state(|| 0u32);

    {
        let (form, failed) = (form.clone(), i18n.t("email_settings.error_loading_email_settings"));
        use_effect_with((account.clone(), *reload), move |(account, _)| {
            if let Some((server, key, _)) = account.clone() {
                spawn_local(async move {
                    match call_get_email_settings(server, key).await {
                        Ok(found) => form.load(found.into()),
                        Err(e) => say_failed(&failed, e),
                    }
                });
            }
        });
    }
    if !form.loaded() {
        return loading();
    }

    let set_up = !form.saved().server.is_empty();
    let bad_port = !form.port.trim().parse::<u16>().is_ok_and(|port| port > 0);
    let bad_from = !validate_email(form.from.trim()).is_empty();
    let bad_username = form.auth && form.username.trim().is_empty();
    // A saved password counts, unless signing in was off until now.
    let bad_password = form.auth && form.password.is_empty() && !(set_up && form.saved().auth);
    let valid = !form.server.trim().is_empty() && !bad_port && !bad_from && !bad_username && !bad_password;
    let recipient = (*to).clone().unwrap_or_else(|| (*own_email).clone());

    let on_save = {
        let (account, form, saving, tried, reload) = (account.clone(), form.clone(), saving.clone(), tried.clone(), reload.clone());
        let (saved, failed) = (i18n.t("email_settings.email_settings_saved"), i18n.t("email_settings.save_settings_failed"));
        Callback::from(move |_: ()| {
            tried.set(true);
            let Some((server, key, _)) = account.clone().filter(|_| valid && !*saving) else { return };
            let mail = (*form).clone();
            let settings = Settings {
                server_name: mail.server.trim().to_string(),
                server_port: mail.port.trim().to_string(),
                from_email: mail.from.trim().to_string(),
                send_mode: "SMTP".to_string(),
                encryption: mail.encryption,
                auth_required: mail.auth,
                email_username: mail.username.trim().to_string(),
                email_password: mail.password,
            };
            let (saving, tried, reload) = (saving.clone(), tried.clone(), reload.clone());
            let (saved, failed) = (saved.clone(), failed.clone());
            saving.set(true);
            spawn_local(async move {
                match call_save_email_settings(server, key, settings).await {
                    Ok(_) => {
                        say(saved);
                        tried.set(false);
                        reload.set(*reload + 1);
                    }
                    Err(e) => say_failed(&failed, e),
                }
                saving.set(false);
            });
        })
    };
    let on_test = {
        let (account, form, testing, tried) = (account.clone(), form.clone(), testing.clone(), tried.clone());
        let recipient = recipient.trim().to_string();
        let message = i18n.t("email_settings.test_message");
        let (sent, failed) = (i18n.t("email_settings.test_email_success"), i18n.t("email_settings.test_email_failed"));
        let retype = i18n.t("email_settings.test_needs_password");
        Callback::from(move |e: SubmitEvent| {
            e.prevent_default();
            tried.set(true);
            let Some((server, key, _)) = account.clone().filter(|_| valid && !*testing) else { return };
            let mail = (*form).clone();
            // The test only knows what's in the form.
            if mail.auth && mail.password.is_empty() {
                return say_failed(&failed, &retype);
            }
            let settings = TestEmailSettings {
                server_name: mail.server.trim().to_string(),
                server_port: mail.port.trim().to_string(),
                from_email: mail.from.trim().to_string(),
                send_mode: "SMTP".to_string(),
                encryption: mail.encryption,
                auth_required: mail.auth,
                email_username: mail.username.trim().to_string(),
                email_password: mail.password,
                to_email: recipient.clone(),
                message: message.clone(),
            };
            let (testing, sent, failed) = (testing.clone(), sent.clone(), failed.clone());
            testing.set(true);
            spawn_local(async move {
                match call_send_test_email(server, key, settings).await {
                    Ok(_) => say(sent),
                    Err(e) => say_failed(&failed, e),
                }
                testing.set(false);
            });
        })
    };
    let on_encryption = form.set::<String>(|f, encryption| {
        // Follow with the port, unless it's one of their own.
        if PORTS.iter().any(|(_, port)| *port == f.port.trim()) {
            if let Some((_, port)) = PORTS.iter().find(|(name, _)| *name == encryption) {
                f.port = port.to_string();
            }
        }
        f.encryption = encryption;
    });
    let on_to = {
        let to = to.clone();
        Callback::from(move |e: InputEvent| to.set(Some(e.target_unchecked_into::<web_sys::HtmlInputElement>().value())))
    };

    let error = |bad: bool, key: &str| (*tried && bad).then(|| i18n.t(key));
    let password_hint = (set_up && form.saved().auth).then(|| i18n.t("email_settings.password_keep"));
    let gmail_hint = form.server.contains("gmail").then(|| i18n.t("email_settings.gmail_app_password_note"));
    let status = if set_up {
        chip(i18n.t("email_settings.is_set_up"), Tone::Good)
    } else {
        chip(i18n.t("email_settings.not_set_up"), Tone::Plain)
    };
    let onsubmit = on_save.reform(|e: SubmitEvent| e.prevent_default());
    html! {
        <>
            <form class="st-form" {onsubmit}>
                <div class="st-choices">
                    { status }
                    <span class="st-choices-label">{ i18n.t("email_settings.fill_in_for") }</span>
                    { for PROVIDERS.iter().map(|(name, server, port, encryption)| {
                        let form = form.clone();
                        let on = form.server == *server;
                        let onclick = Callback::from(move |_: MouseEvent| form.edit(move |f| {
                            f.server = server.to_string();
                            f.port = port.to_string();
                            f.encryption = encryption.to_string();
                            f.auth = true;
                        }));
                        html! { <button type="button" class={classes!("st-choice", on.then_some("is-on"))} {onclick}>{ *name }</button> }
                    }) }
                </div>
                <div class="pm-form-grid">
                    { field(i18n.t("email_settings.smtp_server"), None,
                        error(form.server.trim().is_empty(), "email_settings.smtp_server_required"), html! {
                        <input type="text" class="input" placeholder="smtp.example.com" autocapitalize="none" value={form.server.clone()}
                            oninput={form.typed(|f, v| f.server = v)} />
                    }) }
                    { field(i18n.t("email_settings.port"), None, error(bad_port, "email_settings.smtp_port_required"), html! {
                        <input type="text" class="input" inputmode="numeric" value={form.port.clone()}
                            oninput={form.typed(|f, v| f.port = v)} />
                    }) }
                    { field(i18n.t("email_settings.from_email"), None, error(bad_from, "email_settings.invalid_email_address"), html! {
                        <input type="text" class="input" inputmode="email" placeholder="pinepods@example.com" value={form.from.clone()}
                            oninput={form.typed(|f, v| f.from = v)} />
                    }) }
                    <div class="pm-field">
                        <span class="pm-label">{ i18n.t("email_settings.encryption") }</span>
                        { segments(&i18n.t("email_settings.encryption"),
                            &[("StartTLS", "StartTLS".to_string()), ("SSL/TLS", "SSL/TLS".to_string()), ("none", i18n.t("email_settings.none"))],
                            &form.encryption, on_encryption) }
                    </div>
                </div>
                <button type="submit" hidden=true></button>
            </form>
            { switch_row(i18n.t("email_settings.sign_in"), Some(i18n.t("email_settings.sign_in_about")), form.auth, *saving,
                form.set(|f, on| f.auth = on)) }
            if form.auth {
                <div class="st-form">
                    <div class="pm-form-grid">
                        { field(i18n.t("email_settings.username"), None, error(bad_username, "email_settings.smtp_username_required"), html! {
                            <input type="text" class="input" autocomplete="off" value={form.username.clone()}
                                oninput={form.typed(|f, v| f.username = v)} />
                        }) }
                        { field(i18n.t("email_settings.password"), password_hint.or(gmail_hint),
                            error(bad_password, "email_settings.smtp_password_required"), html! {
                            <input type="password" class="input" autocomplete="new-password" value={form.password.clone()}
                                oninput={form.typed(|f, v| f.password = v)} />
                        }) }
                    </div>
                </div>
            }
            { save_bar(&i18n, &form, *saving, on_save) }
            { heading(i18n.t("email_settings.send_test_email"), Some(i18n.t("email_settings.test_about")), html! {}) }
            <form class="st-form" onsubmit={on_test}>
                <span class="st-input-row">
                    <input type="email" class="input" required=true aria-label={i18n.t("email_settings.test_email_recipient")}
                        placeholder={i18n.t("email_settings.test_email_placeholder")} value={recipient} oninput={on_to} />
                    <button type="submit" class="pm-btn" disabled={*testing}>
                        if *testing { <span class="pm-spinner"></span> } else { <i class="ph ph-paper-plane-tilt"></i> }
                        { i18n.t("email_settings.send_test") }
                    </button>
                </span>
            </form>
        </>
    }
}
