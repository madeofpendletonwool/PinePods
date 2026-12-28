//! Settings: the server's users, for admins.

use super::ui::{
    add_button, chip, empty, field, icon_button, item, lead_initial, loading, say, say_failed, switch, toolbar,
    use_account, use_form, Form, Tone,
};
use crate::components::gen_funcs::{encode_password, validate_email, validate_password, validate_username};
use crate::components::i18n::use_translation;
use crate::components::modal::{ConfirmModal, Modal};
use crate::requests::setting_reqs::{
    call_add_user, call_check_admin, call_delete_user, call_get_user_info, call_set_email, call_set_fullname,
    call_set_isadmin, call_set_password, call_set_username, AddSettingsUserRequest, SettingsUser,
};
use anyhow::Error;
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;

/// The account the server runs its own jobs with. It can't be edited, so it isn't listed.
const SERVER_USER: i32 = 1;

#[derive(Clone, PartialEq)]
enum Open {
    New,
    Edit(SettingsUser),
    Delete(SettingsUser),
}

#[function_component(UserSettings)]
pub fn user_settings() -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let users = use_state(|| None::<Vec<SettingsUser>>);
    let open = use_state(|| None::<Open>);
    let busy = use_state(|| false);
    let reload = use_state(|| 0u32);

    {
        let (users, failed) = (users.clone(), i18n.t("users.load_failed"));
        use_effect_with((account.clone(), *reload), move |(account, _)| {
            if let Some((server, key, _)) = account.clone() {
                spawn_local(async move {
                    match call_get_user_info(server, key).await {
                        Ok(found) => users.set(Some(found.into_iter().filter(|u| u.userid != SERVER_USER).collect())),
                        Err(e) => {
                            say_failed(&failed, e);
                            users.set(Some(Vec::new()));
                        }
                    }
                });
            }
        });
    }

    let close = {
        let open = open.clone();
        Callback::from(move |_: ()| open.set(None))
    };
    let on_saved = {
        let (open, reload) = (open.clone(), reload.clone());
        Callback::from(move |_: ()| {
            open.set(None);
            reload.set(*reload + 1);
        })
    };
    let on_delete = {
        let (account, busy, on_saved) = (account.clone(), busy.clone(), on_saved.clone());
        let (done, failed) = (i18n.t("users.deleted"), i18n.t("users.delete_failed"));
        Callback::from(move |id: i32| {
            let Some((server, key, _)) = account.clone() else { return };
            let (busy, on_saved, done, failed) = (busy.clone(), on_saved.clone(), done.clone(), failed.clone());
            busy.set(true);
            spawn_local(async move {
                match call_delete_user(server, key, id).await {
                    Ok(_) => say(done),
                    Err(e) => say_failed(&failed, e),
                }
                busy.set(false);
                on_saved.emit(());
            });
        })
    };
    let dialog = match (*open).clone() {
        None => html! {},
        Some(Open::New) => html! { <UserDialog user={None::<SettingsUser>} {on_saved} on_close={close} /> },
        Some(Open::Edit(user)) => html! { <UserDialog user={Some(user)} {on_saved} on_close={close} /> },
        Some(Open::Delete(user)) => {
            let id = user.userid;
            html! {
                <ConfirmModal title={i18n.t("users.delete_title").replace("{name}", &user.username)}
                    message={Some(AttrValue::from(i18n.t("users.delete_message")))}
                    confirm_label={i18n.t("settings.delete_user")} cancel_label={Some(AttrValue::from(i18n.t("common.cancel")))}
                    icon={Some(AttrValue::Static("ph-trash"))} danger=true busy={*busy}
                    on_confirm={on_delete.reform(move |_| id)} on_close={close} />
            }
        }
    };

    let me = account.as_ref().map(|(_, _, user_id)| *user_id);
    let show = |which: Open| {
        let open = open.clone();
        Callback::from(move |_: MouseEvent| open.set(Some(which.clone())))
    };
    let entry = |user: &SettingsUser| {
        let is_me = me == Some(user.userid);
        item(
            lead_initial(&user.username),
            html! {
                <>
                    <span>{ &user.username }</span>
                    if user.isadmin != 0 { { chip(i18n.t("users.admin"), Tone::Good) } }
                    if is_me { { chip(i18n.t("users.you"), Tone::Plain) } }
                </>
            },
            html! { { [&user.fullname, &user.email].into_iter().filter(|t| !t.is_empty()).cloned().collect::<Vec<_>>().join(" · ") } },
            html! {
                <>
                    { icon_button("ph-pencil-simple", i18n.t("settings.edit_existing_user"), false, show(Open::Edit(user.clone()))) }
                    if !is_me {
                        { icon_button("ph-trash", i18n.t("settings.delete_user"), false, show(Open::Delete(user.clone()))) }
                    }
                </>
            },
        )
    };
    html! {
        <>
            { dialog }
            { toolbar(i18n.t("users.about"), add_button(i18n.t("users.add"), show(Open::New))) }
            { match &*users {
                None => loading(),
                Some(users) if users.is_empty() => empty("ph-users", i18n.t("users.none")),
                Some(users) => html! { <div class="st-list">{ for users.iter().map(entry) }</div> },
            } }
        </>
    }
}

#[derive(Clone, PartialEq, Default)]
struct Details {
    username: String,
    fullname: String,
    email: String,
    /// Blank keeps an existing user's password.
    password: String,
    admin: bool,
}

/// Creates the user, or sends an existing one's changes and stops at the first failure.
async fn save(server: String, key: String, user: Option<SettingsUser>, was: Details, now: Details, last_admin: String) -> Result<(), Error> {
    let connection = || (server.clone(), key.clone());
    let hashed = |password: &str| encode_password(password).map_err(|e| Error::msg(e.to_string()));
    let Some(user) = user else {
        let request = AddSettingsUserRequest {
            fullname: now.fullname.clone(),
            username: now.username.clone(),
            email: now.email.clone(),
            hash_pw: hashed(&now.password)?,
        };
        call_add_user(server.clone(), key.clone(), &request).await?;
        if now.admin {
            let users = call_get_user_info(server.clone(), key.clone()).await?;
            if let Some(added) = users.iter().find(|u| u.username.eq_ignore_ascii_case(&now.username)) {
                call_set_isadmin(server.clone(), key.clone(), added.userid, true).await?;
            }
        }
        return Ok(());
    };
    let id = user.userid;
    if was.admin && !now.admin {
        let (server, key) = connection();
        if call_check_admin(server, key, id).await?.final_admin {
            return Err(Error::msg(last_admin));
        }
    }
    let (server, key) = connection();
    if now.username != was.username {
        call_set_username(server.clone(), key.clone(), id, now.username).await?;
    }
    if now.fullname != was.fullname {
        call_set_fullname(server.clone(), key.clone(), id, now.fullname).await?;
    }
    if now.email != was.email {
        call_set_email(server.clone(), key.clone(), id, now.email).await?;
    }
    if !now.password.is_empty() {
        call_set_password(server.clone(), key.clone(), id, hashed(&now.password)?).await?;
    }
    if now.admin != was.admin {
        call_set_isadmin(server, key, id, now.admin).await?;
    }
    Ok(())
}

#[derive(Properties, PartialEq)]
struct UserDialogProps {
    /// None to add one.
    user: Option<SettingsUser>,
    on_saved: Callback<()>,
    on_close: Callback<()>,
}

#[function_component(UserDialog)]
fn user_dialog(props: &UserDialogProps) -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let form: Form<Details> = use_form();
    let tried = use_state(|| false);
    let busy = use_state(|| false);
    let is_new = props.user.is_none();

    {
        let form = form.clone();
        use_effect_with(props.user.clone(), move |user| {
            if let Some(user) = user.clone() {
                form.load(Details {
                    username: user.username,
                    fullname: user.fullname,
                    email: user.email,
                    password: String::new(),
                    admin: user.isadmin != 0,
                });
            }
        });
    }

    let bad_username = !validate_username(&form.username).is_empty();
    let bad_email = (is_new || form.email != form.saved().email) && !validate_email(form.email.trim()).is_empty();
    let bad_password = (is_new || !form.password.is_empty()) && !validate_password(&form.password).is_empty();
    let onsubmit = {
        let (form, tried, busy) = (form.clone(), tried.clone(), busy.clone());
        let (user, on_saved) = (props.user.clone(), props.on_saved.clone());
        let done = i18n.t(if is_new { "users.added" } else { "users.saved" });
        let failed = i18n.t(if is_new { "users.add_failed" } else { "users.save_failed" });
        let last_admin = i18n.t("users.last_admin");
        Callback::from(move |e: SubmitEvent| {
            e.prevent_default();
            tried.set(true);
            let Some((server, key, _)) = account.clone() else { return };
            if bad_username || bad_email || bad_password || *busy {
                return;
            }
            let mut now = (*form).clone();
            for text in [&mut now.username, &mut now.fullname, &mut now.email] {
                *text = text.trim().to_string();
            }
            let sent = save(server, key, user.clone(), form.saved().clone(), now, last_admin.clone());
            let (busy, on_saved, done, failed) = (busy.clone(), on_saved.clone(), done.clone(), failed.clone());
            busy.set(true);
            spawn_local(async move {
                match sent.await {
                    Ok(()) => {
                        say(done);
                        on_saved.emit(());
                    }
                    Err(e) => {
                        say_failed(&failed, e);
                        busy.set(false);
                    }
                }
            });
        })
    };

    let error = |bad: bool, key: &str| (*tried && bad).then(|| i18n.t(key));
    let input = |kind: &'static str, value: &str, oninput: Callback<InputEvent>| {
        let autocomplete = if kind == "password" { "new-password" } else { "off" };
        html! { <input type={kind} class="input" {autocomplete} value={value.to_string()} {oninput} /> }
    };
    let title = match &props.user {
        Some(user) => i18n.t("users.edit_title").replace("{name}", &user.username),
        None => i18n.t("users.add"),
    };
    let password_hint = i18n.t(if is_new { "settings.password_min_length" } else { "users.password_keep" });
    html! {
        <Modal {title} icon={Some(AttrValue::Static(if is_new { "ph-user-plus" } else { "ph-user" }))}
            on_close={props.on_close.clone()} dismissible={!*busy}
            footer={html! {
                <>
                    <button type="button" class="pm-btn pm-btn--ghost" onclick={props.on_close.reform(|_: MouseEvent| ())}>{ i18n.t("common.cancel") }</button>
                    <button type="submit" form="user-form" class="pm-btn pm-btn--primary" disabled={*busy || (!is_new && !form.changed())}>
                        if *busy { <span class="pm-spinner"></span> }
                        { if is_new { i18n.t("users.add") } else { i18n.t("settings.save_changes") } }
                    </button>
                </>
            }}>
            <form id="user-form" class="pm-form-grid" {onsubmit}>
                { field(i18n.t("settings.username"), None, error(bad_username, "settings.username_min_length"),
                    input("text", &form.username, form.typed(|f, v| f.username = v))) }
                { field(i18n.t("settings.full_name"), None, None, input("text", &form.fullname, form.typed(|f, v| f.fullname = v))) }
                { field(i18n.t("settings.email"), None, error(bad_email, "settings.please_enter_valid_email"),
                    input("text", &form.email, form.typed(|f, v| f.email = v))) }
                { field(i18n.t(if is_new { "settings.password" } else { "settings.new_password" }), Some(password_hint),
                    error(bad_password, "settings.password_min_length"),
                    input("password", &form.password, form.typed(|f, v| f.password = v))) }
                <div class="pm-card pm-row pm-span-2">
                    <div class="pm-setting-text">
                        <span class="pm-setting-title">{ i18n.t("users.admin") }</span>
                        <span class="pm-setting-desc">{ i18n.t("users.admin_about") }</span>
                    </div>
                    { switch(&i18n.t("users.admin"), form.admin, *busy, form.set(|f, on| f.admin = on)) }
                </div>
            </form>
        </Modal>
    }
}
