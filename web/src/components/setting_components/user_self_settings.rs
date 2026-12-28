//! Settings: the signed-in user's own details, password, and how dates and times are shown.

use super::ui::{field, loading, options, save_bar, say, say_failed, use_account, use_form, row, Form};
use crate::components::context::AppState;
use crate::components::gen_funcs::{encode_password, validate_email, validate_password, validate_username};
use crate::components::i18n::use_translation;
use crate::components::modal::{Modal, ModalSize};
use crate::requests::setting_reqs::{
    call_get_available_languages, call_get_my_user_info, call_set_email, call_set_fullname, call_set_password,
    call_set_username, call_update_date_format, call_update_time_format, call_update_timezone,
    call_update_user_language, MyUserInfo,
};
use anyhow::Error;
use chrono_tz::TZ_VARIANTS;
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;
use yewdux::prelude::*;

const DATE_FORMATS: &[(&str, &str)] = &[
    ("MDY", "MM-DD-YYYY"),
    ("DMY", "DD-MM-YYYY"),
    ("YMD", "YYYY-MM-DD"),
    ("JUL", "YY/DDD (Julian)"),
    ("ISO", "ISO 8601"),
    ("USA", "MM/DD/YYYY"),
    ("EUR", "DD.MM.YYYY"),
    ("JIS", "YYYY-MM-DD (JIS)"),
];

#[derive(Clone, PartialEq, Default)]
struct Account {
    username: String,
    fullname: String,
    email: String,
    language: String,
    timezone: String,
    date_format: String,
    /// "12" or "24".
    time_format: String,
}

impl From<MyUserInfo> for Account {
    fn from(info: MyUserInfo) -> Self {
        Account {
            username: info.username,
            fullname: info.fullname,
            email: info.email,
            language: info.language,
            timezone: info.timezone,
            date_format: info.dateformat,
            time_format: info.timeformat.to_string(),
        }
    }
}

/// Sends what changed, one after the other, and stops at the first failure.
async fn save(server: &str, key: &str, user_id: i32, was: &Account, now: &Account) -> Result<(), Error> {
    let (server, key) = (|| server.to_string(), || key.to_string());
    if now.username != was.username {
        call_set_username(server(), key(), user_id, now.username.trim().to_string()).await?;
    }
    if now.fullname != was.fullname {
        call_set_fullname(server(), key(), user_id, now.fullname.trim().to_string()).await?;
    }
    if now.email != was.email {
        call_set_email(server(), key(), user_id, now.email.trim().to_string()).await?;
    }
    if now.timezone != was.timezone {
        call_update_timezone(server(), key(), user_id, now.timezone.clone()).await?;
    }
    if now.date_format != was.date_format {
        call_update_date_format(server(), key(), user_id, now.date_format.clone()).await?;
    }
    if now.time_format != was.time_format {
        call_update_time_format(server(), key(), user_id, now.time_format.parse()?).await?;
    }
    if now.language != was.language {
        call_update_user_language(server(), key(), user_id, now.language.clone()).await?;
    }
    Ok(())
}

#[function_component(UserSelfSettings)]
pub fn user_self_settings() -> Html {
    let (i18n, set_language) = use_translation();
    let account = use_account();
    let form: Form<Account> = use_form();
    let languages = use_state(Vec::<(String, String)>::new);
    let saving = use_state(|| false);
    // Bumped to read the account again.
    let reload = use_state(|| 0u32);
    let changing_password = use_state(|| false);

    {
        let (form, failed) = (form.clone(), i18n.t("settings.load_account_failed"));
        use_effect_with((account.clone(), *reload), move |(account, _)| {
            if let Some((server, key, user_id)) = account.clone() {
                spawn_local(async move {
                    match call_get_my_user_info(&server, key, user_id).await {
                        Ok(info) => form.load(info.into()),
                        Err(e) => say_failed(&failed, e),
                    }
                });
            }
        });
    }
    {
        let languages = languages.clone();
        use_effect_with(account.clone(), move |account| {
            if let Some((server, ..)) = account.clone() {
                spawn_local(async move {
                    if let Ok(found) = call_get_available_languages(server).await {
                        languages.set(found.into_iter().map(|l| (l.code, l.name)).collect());
                    }
                });
            }
        });
    }

    if !form.loaded() {
        return loading();
    }

    let username_error = (!validate_username(&form.username).is_empty()).then(|| i18n.t("settings.username_min_length"));
    let email_error = (form.email != form.saved().email && !validate_email(form.email.trim()).is_empty())
        .then(|| i18n.t("settings.please_enter_valid_email"));

    let on_save = {
        let (form, saving, reload, account) = (form.clone(), saving.clone(), reload.clone(), account.clone());
        let valid = username_error.is_none() && email_error.is_none();
        let (saved, failed) = (i18n.t("settings.account_saved"), i18n.t("settings.account_save_failed"));
        Callback::from(move |_: ()| {
            let Some((server, key, user_id)) = account.clone().filter(|_| valid && !*saving) else { return };
            let (was, now) = (form.saved().clone(), (*form).clone());
            let (saving, reload, set_language) = (saving.clone(), reload.clone(), set_language.clone());
            let (saved, failed) = (saved.clone(), failed.clone());
            saving.set(true);
            spawn_local(async move {
                match save(&server, &key, user_id, &was, &now).await {
                    Ok(()) => {
                        if now.language != was.language {
                            set_language.emit(now.language.clone());
                        }
                        // The rest of the app shows these too.
                        Dispatch::<AppState>::global().reduce_mut(|state| {
                            if let Some(details) = state.user_details.as_mut() {
                                details.Username = Some(now.username.trim().to_string());
                                details.Fullname = Some(now.fullname.trim().to_string());
                                details.Email = Some(now.email.trim().to_string());
                            }
                            state.store_app_state();
                        });
                        say(saved);
                    }
                    Err(e) => say_failed(&failed, e),
                }
                saving.set(false);
                reload.set(*reload + 1);
            });
        })
    };
    let on_submit = on_save.reform(|e: SubmitEvent| e.prevent_default());

    // A language the server no longer lists stays selectable while it's the chosen one.
    let mut language_choices = (*languages).clone();
    if !language_choices.iter().any(|(code, _)| *code == form.language) {
        language_choices.push((form.language.clone(), form.language.clone()));
    }
    let input = |kind: &'static str, autocomplete: &'static str, value: &str, oninput: Callback<InputEvent>| {
        html! { <input type={kind} class="input" {autocomplete} value={value.to_string()} {oninput} /> }
    };
    // Without it, a select with nothing chosen would show its first option as if it were.
    let unset = |value: &str| (value.is_empty()).then(|| html! { <option value="" selected=true>{ "—" }</option> });
    let dialog = *changing_password;
    let show_dialog = |show: bool| {
        let changing_password = changing_password.clone();
        Callback::from(move |_: ()| changing_password.set(show))
    };

    html! {
        <>
            <form class="st-form" onsubmit={on_submit}>
                <div class="pm-form-grid">
                    { field(i18n.t("settings.username"), None, username_error,
                        input("text", "username", &form.username, form.typed(|f, v| f.username = v))) }
                    { field(i18n.t("settings.full_name"), None, None,
                        input("text", "name", &form.fullname, form.typed(|f, v| f.fullname = v))) }
                    <div class="pm-span-2">
                        { field(i18n.t("settings.email"), Some(i18n.t("settings.email_hint")), email_error,
                            input("email", "email", &form.email, form.typed(|f, v| f.email = v))) }
                    </div>
                    { field(i18n.t("settings.language"), None, None, html! {
                        <select class="select" onchange={form.picked(|f, v| f.language = v)}>
                            { options(language_choices.iter().map(|(code, name)| (code.as_str(), name.clone())), &form.language) }
                        </select>
                    }) }
                    { field(i18n.t("settings.timezone"), None, None, html! {
                        <select class="select" onchange={form.picked(|f, v| f.timezone = v)}>
                            { unset(&form.timezone) }
                            { options(TZ_VARIANTS.iter().map(|tz| (tz.name(), tz.name().replace('_', " "))), &form.timezone) }
                        </select>
                    }) }
                    { field(i18n.t("settings.date_format"), None, None, html! {
                        <select class="select" onchange={form.picked(|f, v| f.date_format = v)}>
                            { unset(&form.date_format) }
                            { options(DATE_FORMATS.iter().map(|(value, label)| (*value, label.to_string())), &form.date_format) }
                        </select>
                    }) }
                    { field(i18n.t("settings.time_format"), None, None, html! {
                        <select class="select" onchange={form.picked(|f, v| f.time_format = v)}>
                            { options([("12", i18n.t("settings.12_hour")), ("24", i18n.t("settings.24_hour"))], &form.time_format) }
                        </select>
                    }) }
                </div>
                // Lets Enter save.
                <button type="submit" hidden=true></button>
            </form>
            { save_bar(&i18n, &form, *saving, on_save) }
            { row(i18n.t("settings.password"), Some(i18n.t("settings.password_about")), html! {
                <button type="button" class="pm-btn pm-btn--sm" onclick={show_dialog(true).reform(|_: MouseEvent| ())}>
                    { i18n.t("settings.change_password") }
                </button>
            }) }
            if dialog { <PasswordDialog on_close={show_dialog(false)} /> }
        </>
    }
}

#[derive(Clone, PartialEq, Default)]
struct Passwords {
    new: String,
    again: String,
}

#[derive(Properties, PartialEq)]
struct PasswordDialogProps {
    on_close: Callback<()>,
}

#[function_component(PasswordDialog)]
fn password_dialog(props: &PasswordDialogProps) -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let form: Form<Passwords> = use_form();
    let tried = use_state(|| false);
    let busy = use_state(|| false);

    let too_short = !validate_password(&form.new).is_empty();
    let differ = form.new != form.again;
    let on_submit = {
        let (form, tried, busy, on_close) = (form.clone(), tried.clone(), busy.clone(), props.on_close.clone());
        let (saved, failed) = (i18n.t("settings.password_changed"), i18n.t("settings.password_change_failed"));
        Callback::from(move |e: SubmitEvent| {
            e.prevent_default();
            tried.set(true);
            let Some((server, key, user_id)) = account.clone() else { return };
            if too_short || differ || *busy {
                return;
            }
            let hashed = match encode_password(&form.new) {
                Ok(hashed) => hashed,
                Err(e) => return say_failed(&failed, e),
            };
            busy.set(true);
            let (busy, on_close, saved, failed) = (busy.clone(), on_close.clone(), saved.clone(), failed.clone());
            spawn_local(async move {
                match call_set_password(server, key, user_id, hashed).await {
                    Ok(_) => {
                        say(saved);
                        on_close.emit(());
                    }
                    Err(e) => {
                        say_failed(&failed, e);
                        busy.set(false);
                    }
                }
            });
        })
    };
    let input = |oninput: Callback<InputEvent>, value: &str| {
        html! { <input type="password" class="input" autocomplete="new-password" value={value.to_string()} {oninput} /> }
    };
    html! {
        <Modal title={i18n.t("settings.change_password")} icon={Some(AttrValue::Static("ph-key"))} size={ModalSize::Sm}
            on_close={props.on_close.clone()} dismissible={!*busy}
            footer={html! {
                <>
                    <button type="button" class="pm-btn pm-btn--ghost" onclick={props.on_close.reform(|_: MouseEvent| ())}>{ i18n.t("common.cancel") }</button>
                    <button type="submit" form="change-password" class="pm-btn pm-btn--primary" disabled={*busy}>
                        if *busy { <span class="pm-spinner"></span> }
                        { i18n.t("settings.change_password") }
                    </button>
                </>
            }}>
            <form id="change-password" class="pm-body-form" onsubmit={on_submit}>
                { field(i18n.t("settings.new_password"), Some(i18n.t("settings.password_min_length")),
                    (*tried && too_short).then(|| i18n.t("settings.password_min_length")),
                    input(form.typed(|f, v| f.new = v), &form.new)) }
                { field(i18n.t("settings.confirm_new_password"), None,
                    (*tried && !too_short && differ).then(|| i18n.t("settings.passwords_do_not_match")),
                    input(form.typed(|f, v| f.again = v), &form.again)) }
            </form>
        </Modal>
    }
}
