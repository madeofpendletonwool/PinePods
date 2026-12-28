//! Settings: single sign-on providers, for admins.

use super::ui::{
    add_button, chip, empty, field, icon_button, item, lead_icon, loading, say, say_failed, toolbar,
    use_account, use_form, Form, Tone,
};
use crate::components::i18n::use_translation;
use crate::components::modal::{ConfirmModal, CopyField, Modal, ModalSize};
use crate::requests::setting_reqs::{
    call_add_oidc_provider, call_discover_oidc_provider, call_list_oidc_providers, call_remove_oidc_provider,
    call_update_oidc_provider, AddOIDCProviderRequest, OIDCProvider,
};
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;

const STANDARD_SCOPES: &[&str] = &["openid", "email", "profile"];
const GITHUB_SCOPES: &[&str] = &["read:user", "user:email"];

#[derive(Clone, PartialEq)]
enum Open {
    New,
    Edit(OIDCProvider),
    Remove(OIDCProvider),
}

#[function_component(OIDCSettings)]
pub fn oidc_settings() -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let providers = use_state(|| None::<Vec<OIDCProvider>>);
    let open = use_state(|| None::<Open>);
    let busy = use_state(|| false);
    let reload = use_state(|| 0u32);

    {
        let (providers, failed) = (providers.clone(), i18n.t("oidc.failed_to_fetch_oidc_providers"));
        use_effect_with((account.clone(), *reload), move |(account, _)| {
            if let Some((server, key, _)) = account.clone() {
                spawn_local(async move {
                    match call_list_oidc_providers(server, key).await {
                        Ok(found) => providers.set(Some(found)),
                        Err(e) => {
                            say_failed(&failed, e);
                            providers.set(Some(Vec::new()));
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
    let on_remove = {
        let (account, busy, on_saved) = (account.clone(), busy.clone(), on_saved.clone());
        let (done, failed) = (i18n.t("oidc.provider_successfully_removed"), i18n.t("oidc.failed_to_remove_provider"));
        Callback::from(move |id: i32| {
            let Some((server, key, _)) = account.clone() else { return };
            let (busy, on_saved, done, failed) = (busy.clone(), on_saved.clone(), done.clone(), failed.clone());
            busy.set(true);
            spawn_local(async move {
                match call_remove_oidc_provider(server, key, id).await {
                    Ok(_) => say(done),
                    Err(e) => say_failed(&failed, e),
                }
                busy.set(false);
                on_saved.emit(());
            });
        })
    };

    let server = account.as_ref().map(|(server, ..)| server.clone()).unwrap_or_default();
    let redirect = format!("{server}/api/auth/callback");
    let dialog = match (*open).clone() {
        None => html! {},
        Some(Open::New) => html! { <ProviderDialog provider={None::<OIDCProvider>} redirect={redirect.clone()} {on_saved} on_close={close} /> },
        Some(Open::Edit(provider)) => html! { <ProviderDialog provider={Some(provider)} redirect={redirect.clone()} {on_saved} on_close={close} /> },
        Some(Open::Remove(provider)) => {
            let id = provider.provider_id;
            html! {
                <ConfirmModal title={i18n.t("oidc.remove_title").replace("{name}", &provider.provider_name)}
                    message={Some(AttrValue::from(i18n.t("oidc.remove_message")))}
                    confirm_label={i18n.t("common.remove")} cancel_label={Some(AttrValue::from(i18n.t("common.cancel")))}
                    icon={Some(AttrValue::Static("ph-trash"))} danger=true busy={*busy}
                    on_confirm={on_remove.reform(move |_| id)} on_close={close} />
            }
        }
    };

    let show = |which: Open| {
        let open = open.clone();
        Callback::from(move |_: MouseEvent| open.set(Some(which.clone())))
    };
    let entry = |provider: &OIDCProvider| {
        let host = web_sys::Url::new(&provider.authorization_url)
            .map(|url| url.host())
            .unwrap_or_else(|_| provider.authorization_url.clone());
        item(
            lead_icon("ph-fingerprint"),
            html! {
                <>
                    <span>{ &provider.provider_name }</span>
                    if provider.initialized_from_env { { chip(i18n.t("oidc.environment"), Tone::Plain) } }
                </>
            },
            html! { { host } },
            html! {
                <>
                    { icon_button("ph-pencil-simple", i18n.t("common.edit"), false, show(Open::Edit(provider.clone()))) }
                    // The server would add it back from its environment.
                    if !provider.initialized_from_env {
                        { icon_button("ph-trash", i18n.t("common.remove"), false, show(Open::Remove(provider.clone()))) }
                    }
                </>
            },
        )
    };
    html! {
        <>
            { dialog }
            { toolbar(i18n.t("oidc.about"), add_button(i18n.t("oidc.add_provider"), show(Open::New))) }
            { match &*providers {
                None => loading(),
                Some(providers) if providers.is_empty() => empty("ph-fingerprint", i18n.t("oidc.no_oidc_providers_configured")),
                Some(providers) => html! {
                    <>
                        <div class="st-list">{ for providers.iter().map(entry) }</div>
                        <div class="st-form">
                            <div class="pm-field">
                                <CopyField value={redirect} label={Some(AttrValue::from(i18n.t("oidc.oidc_redirect_url")))} />
                                <span class="pm-hint">{ i18n.t("oidc.use_this_url_when_configuring") }</span>
                            </div>
                        </div>
                    </>
                },
            } }
        </>
    }
}

#[derive(Clone, PartialEq)]
struct Provider {
    name: String,
    client_id: String,
    /// Blank keeps the saved one.
    client_secret: String,
    auth_url: String,
    token_url: String,
    user_info_url: String,
    scopes: Vec<String>,
    button_text: String,
    button_color: String,
    button_text_color: String,
    icon_svg: String,
    name_claim: String,
    email_claim: String,
    username_claim: String,
    roles_claim: String,
    user_role: String,
    admin_role: String,
}

impl Default for Provider {
    fn default() -> Self {
        let blank = String::new;
        Provider {
            name: blank(),
            client_id: blank(),
            client_secret: blank(),
            auth_url: blank(),
            token_url: blank(),
            user_info_url: blank(),
            scopes: Vec::new(),
            button_text: blank(),
            button_color: "#000000".to_string(),
            button_text_color: "#ffffff".to_string(),
            icon_svg: blank(),
            name_claim: blank(),
            email_claim: blank(),
            username_claim: blank(),
            roles_claim: blank(),
            user_role: blank(),
            admin_role: blank(),
        }
    }
}

impl From<OIDCProvider> for Provider {
    fn from(p: OIDCProvider) -> Self {
        Provider {
            name: p.provider_name,
            client_id: p.client_id,
            client_secret: String::new(),
            auth_url: p.authorization_url,
            token_url: p.token_url,
            user_info_url: p.user_info_url,
            scopes: p.scope.split([' ', ',']).filter(|s| !s.is_empty()).map(str::to_string).collect(),
            button_text: p.button_text,
            button_color: p.button_color,
            button_text_color: p.button_text_color,
            icon_svg: p.icon_svg.unwrap_or_default(),
            name_claim: p.name_claim.unwrap_or_default(),
            email_claim: p.email_claim.unwrap_or_default(),
            username_claim: p.username_claim.unwrap_or_default(),
            roles_claim: p.roles_claim.unwrap_or_default(),
            user_role: p.user_role.unwrap_or_default(),
            admin_role: p.admin_role.unwrap_or_default(),
        }
    }
}

impl Provider {
    fn is_github(&self) -> bool {
        [&self.auth_url, &self.token_url, &self.user_info_url].iter().any(|url| url.contains("github.com"))
    }

    /// The scopes asked for when none are chosen.
    fn default_scopes(&self) -> &'static [&'static str] {
        if self.is_github() { GITHUB_SCOPES } else { STANDARD_SCOPES }
    }

    fn request(self) -> AddOIDCProviderRequest {
        let scope = if !self.scopes.is_empty() {
            self.scopes.join(" ")
        } else {
            self.default_scopes().join(if self.is_github() { "," } else { " " })
        };
        AddOIDCProviderRequest {
            provider_name: self.name,
            client_id: self.client_id,
            client_secret: self.client_secret,
            authorization_url: self.auth_url,
            token_url: self.token_url,
            user_info_url: self.user_info_url,
            button_text: self.button_text,
            scope: Some(scope),
            button_color: Some(self.button_color),
            button_text_color: Some(self.button_text_color),
            icon_svg: Some(self.icon_svg),
            name_claim: Some(self.name_claim),
            email_claim: Some(self.email_claim),
            username_claim: Some(self.username_claim),
            roles_claim: Some(self.roles_claim),
            user_role: Some(self.user_role),
            admin_role: Some(self.admin_role),
        }
    }
}

#[derive(Properties, PartialEq)]
struct ProviderDialogProps {
    /// None to add one.
    provider: Option<OIDCProvider>,
    redirect: String,
    on_saved: Callback<()>,
    on_close: Callback<()>,
}

#[function_component(ProviderDialog)]
fn provider_dialog(props: &ProviderDialogProps) -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let form: Form<Provider> = use_form();
    let discovery = use_state(String::new);
    let discovering = use_state(|| false);
    let busy = use_state(|| false);
    let is_new = props.provider.is_none();

    {
        let form = form.clone();
        use_effect_with(props.provider.clone(), move |provider| {
            if let Some(provider) = provider.clone() {
                form.load(provider.into());
            }
        });
    }

    let on_discover = {
        let (account, form, discovery, discovering) = (account.clone(), form.clone(), discovery.clone(), discovering.clone());
        let (done, failed) = (i18n.t("oidc.discovery_succeeded"), i18n.t("oidc.discovery_failed"));
        Callback::from(move |_: MouseEvent| {
            let address = discovery.trim().to_string();
            let Some((server, key, _)) = account.clone().filter(|_| !address.is_empty() && !*discovering) else { return };
            let (form, discovering, done, failed) = (form.clone(), discovering.clone(), done.clone(), failed.clone());
            discovering.set(true);
            spawn_local(async move {
                match call_discover_oidc_provider(server, key, address).await {
                    Ok(found) => {
                        form.edit(move |f| {
                            f.auth_url = found.authorization_endpoint;
                            f.token_url = found.token_endpoint;
                            f.user_info_url = found.userinfo_endpoint;
                        });
                        say(done);
                    }
                    Err(e) => say_failed(&failed, e),
                }
                discovering.set(false);
            });
        })
    };
    let onsubmit = {
        let (form, busy, on_saved) = (form.clone(), busy.clone(), props.on_saved.clone());
        let id = props.provider.as_ref().map(|p| p.provider_id);
        let done = i18n.t(if is_new { "oidc.oidc_provider_successfully_added" } else { "oidc.oidc_provider_successfully_updated" });
        let failed = i18n.t(if is_new { "oidc.failed_to_add_provider" } else { "oidc.failed_to_update_provider" });
        Callback::from(move |e: SubmitEvent| {
            e.prevent_default();
            let Some((server, key, _)) = account.clone().filter(|_| !*busy) else { return };
            let request = (*form).clone().request();
            let (busy, on_saved, done, failed) = (busy.clone(), on_saved.clone(), done.clone(), failed.clone());
            busy.set(true);
            spawn_local(async move {
                let sent = match id {
                    Some(id) => call_update_oidc_provider(server, key, id, request).await,
                    None => call_add_oidc_provider(server, key, request).await.map(|_| ()),
                };
                match sent {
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

    let text = |label: &str, placeholder: &'static str, required: bool, value: &str, set: fn(&mut Provider, String)| {
        field(i18n.t(label), None, None, html! {
            <input type="text" class="input" autocomplete="off" {placeholder} {required}
                value={value.to_string()} oninput={form.typed(set)} />
        })
    };
    let address = |label: &str, placeholder: &'static str, value: &str, set: fn(&mut Provider, String)| {
        field(i18n.t(label), None, None, html! {
            <input type="url" class="input" {placeholder} required=true value={value.to_string()} oninput={form.typed(set)} />
        })
    };
    let color = |label: &str, value: &str, set: fn(&mut Provider, String)| {
        field(i18n.t(label), None, None, html! {
            <input type="color" class="input pm-color" value={value.to_string()} oninput={form.typed(set)} />
        })
    };

    // Known scopes, and any others this provider was set up with.
    let mut scopes: Vec<String> = form.default_scopes().iter().map(|s| s.to_string()).collect();
    for scope in form.saved().scopes.iter().chain(&form.scopes) {
        if !scopes.contains(scope) {
            scopes.push(scope.clone());
        }
    }
    let toggle_scope = {
        let form = form.clone();
        Callback::from(move |scope: String| {
            form.edit(move |f| {
                // With none chosen the defaults are used, so start from what's shown as on.
                if f.scopes.is_empty() {
                    f.scopes = f.default_scopes().iter().map(|s| s.to_string()).collect();
                }
                match f.scopes.iter().position(|s| *s == scope) {
                    Some(at) => drop(f.scopes.remove(at)),
                    None => f.scopes.push(scope),
                }
            })
        })
    };
    let scope_chip = |scope: &String| {
        let on = if form.scopes.is_empty() {
            form.default_scopes().contains(&scope.as_str())
        } else {
            form.scopes.contains(scope)
        };
        let onclick = {
            let scope = scope.clone();
            toggle_scope.reform(move |_: MouseEvent| scope.clone())
        };
        html! {
            <button type="button" class={classes!("st-choice", on.then_some("is-on"))} aria-pressed={on.to_string()} {onclick}>
                if on { <i class="ph ph-check"></i> }
                { scope }
            </button>
        }
    };

    let has_claims = [&form.name_claim, &form.email_claim, &form.username_claim, &form.roles_claim, &form.user_role, &form.admin_role]
        .iter()
        .any(|claim| !claim.is_empty());
    let secret_hint = (!is_new).then(|| i18n.t("oidc.secret_keep"));
    let title = i18n.t(if is_new { "oidc.add_oidc_provider" } else { "oidc.edit_oidc_provider" });
    let on_discovery = {
        let discovery = discovery.clone();
        Callback::from(move |e: InputEvent| discovery.set(e.target_unchecked_into::<web_sys::HtmlInputElement>().value()))
    };
    html! {
        <Modal {title} icon={Some(AttrValue::Static("ph-fingerprint"))} size={ModalSize::Lg}
            on_close={props.on_close.clone()} dismissible={!*busy}
            footer={html! {
                <>
                    <button type="button" class="pm-btn pm-btn--ghost" onclick={props.on_close.reform(|_: MouseEvent| ())}>{ i18n.t("common.cancel") }</button>
                    <button type="submit" form="oidc-provider-form" class="pm-btn pm-btn--primary" disabled={*busy}>
                        if *busy { <span class="pm-spinner"></span> }
                        { i18n.t(if is_new { "common.add" } else { "settings.save_changes" }) }
                    </button>
                </>
            }}>
            <div class="pm-field">
                <CopyField value={props.redirect.clone()} label={Some(AttrValue::from(i18n.t("oidc.oidc_redirect_url")))} />
                <span class="pm-hint">{ i18n.t("oidc.use_this_url_when_configuring") }</span>
            </div>
            <form id="oidc-provider-form" class="pm-form-grid" {onsubmit}>
                <div class="pm-span-2">
                    { text("oidc.provider_name", "Authentik", true, &form.name, |f, v| f.name = v) }
                </div>
                { text("oidc.client_id", "", true, &form.client_id, |f, v| f.client_id = v) }
                { field(i18n.t("oidc.client_secret"), secret_hint, None, html! {
                    <input type="password" class="input" autocomplete="new-password" required={is_new}
                        value={form.client_secret.clone()} oninput={form.typed(|f, v| f.client_secret = v)} />
                }) }

                <h3 class="pm-section-head pm-span-2">{ i18n.t("oidc.addresses") }</h3>
                <div class="pm-span-2">
                    { field(i18n.t("oidc.discovery_url"), Some(i18n.t("oidc.discovery_hint")), None, html! {
                        <span class="st-input-row">
                            <input type="url" class="input" placeholder="https://auth.example.com/application/o/pinepods/"
                                value={(*discovery).clone()} oninput={on_discovery} />
                            <button type="button" class="pm-btn" onclick={on_discover} disabled={*discovering || discovery.trim().is_empty()}>
                                if *discovering { <span class="pm-spinner"></span> } else { <i class="ph ph-magic-wand"></i> }
                                { i18n.t("oidc.discover") }
                            </button>
                        </span>
                    }) }
                </div>
                { address("oidc.authorization_url", "https://provider.com/oauth2/auth", &form.auth_url, |f, v| f.auth_url = v) }
                { address("oidc.token_url", "https://provider.com/oauth2/token", &form.token_url, |f, v| f.token_url = v) }
                <div class="pm-span-2">
                    { address("oidc.user_info_url", "https://provider.com/oauth2/userinfo", &form.user_info_url, |f, v| f.user_info_url = v) }
                </div>
                <div class="pm-field pm-span-2" role="group" aria-label={i18n.t("oidc.scopes")}>
                    <span class="pm-label">{ i18n.t("oidc.scopes") }</span>
                    <div class="st-choices">{ for scopes.iter().map(scope_chip) }</div>
                    if form.is_github() { <span class="pm-hint">{ i18n.t("oidc.github_no_standard_scopes") }</span> }
                </div>

                <h3 class="pm-section-head pm-span-2">{ i18n.t("oidc.button") }</h3>
                { text("oidc.button_text", "Login with Provider", true, &form.button_text, |f, v| f.button_text = v) }
                <div class="st-pair">
                    { color("oidc.button_color", &form.button_color, |f, v| f.button_color = v) }
                    { color("oidc.button_text_color", &form.button_text_color, |f, v| f.button_text_color = v) }
                </div>
                <div class="pm-span-2">
                    { field(i18n.t("oidc.icon_svg_optional"), None, None, html! {
                        <textarea class="input st-mono" rows="2" placeholder="<svg>...</svg>" value={form.icon_svg.clone()}
                            oninput={form.typed(|f, v| f.icon_svg = v)} />
                    }) }
                </div>

                <details class="pm-disclosure pm-span-2" open={has_claims}>
                    <summary>{ i18n.t("oidc.claims") }</summary>
                    <div class="pm-form-grid">
                        { text("oidc.name_claim", "name", false, &form.name_claim, |f, v| f.name_claim = v) }
                        { text("oidc.email_claim", "email", false, &form.email_claim, |f, v| f.email_claim = v) }
                        { text("oidc.username_claim", "preferred_username", false, &form.username_claim, |f, v| f.username_claim = v) }
                        { text("oidc.roles_claim", "groups", false, &form.roles_claim, |f, v| f.roles_claim = v) }
                        { text("oidc.user_role", "", false, &form.user_role, |f, v| f.user_role = v) }
                        { text("oidc.admin_role", "", false, &form.admin_role, |f, v| f.admin_role = v) }
                    </div>
                </details>
            </form>
        </Modal>
    }
}
