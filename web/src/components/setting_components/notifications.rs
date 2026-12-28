//! Settings: where new-episode notifications are sent. Each service keeps its own settings.

use super::ui::{chip, field, loading, save_bar, say, say_failed, segments, switch_row, use_account, use_form, Form, Tone};
use crate::components::i18n::use_translation;
use crate::requests::setting_reqs::{
    call_get_notification_settings, call_test_notification, call_update_notification_settings,
    NotificationSettings as Settings,
};
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;

const PLATFORMS: &[(&str, &str)] = &[("ntfy", "ntfy"), ("gotify", "Gotify"), ("http", "HTTP")];

#[derive(Clone, PartialEq, Default)]
struct Service {
    platform: String,
    enabled: bool,
    ntfy_server: String,
    ntfy_topic: String,
    ntfy_username: String,
    ntfy_password: String,
    ntfy_token: String,
    gotify_url: String,
    gotify_token: String,
    http_url: String,
    http_token: String,
    http_method: String,
}

impl Service {
    fn new(platform: &str) -> Self {
        Service {
            platform: platform.to_string(),
            ntfy_server: "https://ntfy.sh".to_string(),
            http_method: "POST".to_string(),
            ..Default::default()
        }
    }

    /// Whether it has what it needs to send anything.
    fn complete(&self) -> bool {
        let given = |value: &String| !value.trim().is_empty();
        match self.platform.as_str() {
            "ntfy" => given(&self.ntfy_server) && given(&self.ntfy_topic),
            "gotify" => given(&self.gotify_url) && given(&self.gotify_token),
            _ => given(&self.http_url),
        }
    }
}

impl From<Settings> for Service {
    fn from(s: Settings) -> Self {
        let blank = Service::new(&s.platform);
        let or = |value: Option<String>, default: String| value.filter(|v| !v.is_empty()).unwrap_or(default);
        Service {
            enabled: s.enabled,
            ntfy_server: or(s.ntfy_server_url, blank.ntfy_server),
            ntfy_topic: s.ntfy_topic.unwrap_or_default(),
            ntfy_username: s.ntfy_username.unwrap_or_default(),
            ntfy_password: s.ntfy_password.unwrap_or_default(),
            ntfy_token: s.ntfy_access_token.unwrap_or_default(),
            gotify_url: s.gotify_url.unwrap_or_default(),
            gotify_token: s.gotify_token.unwrap_or_default(),
            http_url: s.http_url.unwrap_or_default(),
            http_token: s.http_token.unwrap_or_default(),
            http_method: or(s.http_method, blank.http_method),
            platform: s.platform,
        }
    }
}

impl From<Service> for Settings {
    fn from(s: Service) -> Self {
        // Another service's fields are left out, as the server keeps one set per service.
        let of = |platform: &str, value: &String| (s.platform == platform).then(|| value.trim().to_string());
        Settings {
            enabled: s.enabled,
            ntfy_topic: of("ntfy", &s.ntfy_topic),
            ntfy_server_url: of("ntfy", &s.ntfy_server),
            ntfy_username: of("ntfy", &s.ntfy_username),
            ntfy_password: of("ntfy", &s.ntfy_password),
            ntfy_access_token: of("ntfy", &s.ntfy_token),
            gotify_url: of("gotify", &s.gotify_url),
            gotify_token: of("gotify", &s.gotify_token),
            http_url: of("http", &s.http_url),
            http_token: of("http", &s.http_token),
            http_method: of("http", &s.http_method),
            platform: s.platform,
        }
    }
}

#[function_component(NotificationOptions)]
pub fn notification_options() -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let services = use_state(|| None::<Vec<Service>>);
    // The service on screen.
    let form: Form<Service> = use_form();
    let busy = use_state(|| false);
    let tried = use_state(|| false);

    {
        let (services, form, failed) = (services.clone(), form.clone(), i18n.t("notifications.load_failed"));
        use_effect_with(account.clone(), move |account| {
            if let Some((server, key, user_id)) = account.clone() {
                spawn_local(async move {
                    match call_get_notification_settings(server, key, user_id).await {
                        Ok(found) => {
                            let saved: Vec<Service> = found.settings.into_iter().map(Service::from).collect();
                            let all: Vec<Service> = PLATFORMS
                                .iter()
                                .map(|(id, _)| saved.iter().find(|s| s.platform == *id).cloned().unwrap_or_else(|| Service::new(id)))
                                .collect();
                            if let Some(first) = all.iter().find(|s| s.enabled).or(all.first()) {
                                form.load(first.clone());
                            }
                            services.set(Some(all));
                        }
                        Err(e) => say_failed(&failed, e),
                    }
                });
            }
        });
    }
    let Some(all) = (*services).clone().filter(|_| form.loaded()) else { return loading() };

    let on_platform = {
        let (all, form, tried) = (all.clone(), form.clone(), tried.clone());
        Callback::from(move |platform: String| {
            if let Some(service) = all.iter().find(|s| s.platform == platform) {
                tried.set(false);
                form.load(service.clone());
            }
        })
    };
    let incomplete = form.enabled && !form.complete();
    let on_save = {
        let (account, all, services, form) = (account.clone(), all.clone(), services.clone(), form.clone());
        let (busy, tried) = (busy.clone(), tried.clone());
        let (saved, failed) = (i18n.t("notifications.settings_saved_success"), i18n.t("notifications.save_settings_failed"));
        Callback::from(move |_: ()| {
            tried.set(true);
            let Some((server, key, user_id)) = account.clone().filter(|_| !incomplete && !*busy) else { return };
            let now = (*form).clone();
            let (mut all, services, form) = (all.clone(), services.clone(), form.clone());
            let (busy, saved, failed) = (busy.clone(), saved.clone(), failed.clone());
            busy.set(true);
            spawn_local(async move {
                match call_update_notification_settings(server, key, user_id, now.clone().into()).await {
                    Ok(_) => {
                        if let Some(service) = all.iter_mut().find(|s| s.platform == now.platform) {
                            *service = now.clone();
                        }
                        services.set(Some(all));
                        form.load(now);
                        say(saved);
                    }
                    Err(e) => say_failed(&failed, e),
                }
                busy.set(false);
            });
        })
    };
    let on_test = {
        let (busy, platform) = (busy.clone(), form.platform.clone());
        let (sent, failed) = (i18n.t("notifications.test_notification_success"), i18n.t("notifications.test_notification_failed"));
        Callback::from(move |_: MouseEvent| {
            let Some((server, key, user_id)) = account.clone().filter(|_| !*busy) else { return };
            let (busy, platform, sent, failed) = (busy.clone(), platform.clone(), sent.clone(), failed.clone());
            busy.set(true);
            spawn_local(async move {
                match call_test_notification(server, key, user_id, platform).await {
                    Ok(_) => say(sent),
                    Err(e) => say_failed(&failed, e),
                }
                busy.set(false);
            });
        })
    };

    let platforms: Vec<(&'static str, String)> = PLATFORMS.iter().map(|(id, name)| (*id, name.to_string())).collect();
    let on: Vec<String> = PLATFORMS
        .iter()
        .filter(|(id, _)| all.iter().any(|s| s.platform == *id && s.enabled))
        .map(|(_, name)| name.to_string())
        .collect();
    let status = if on.is_empty() {
        chip(i18n.t("notifications.none_on"), Tone::Plain)
    } else {
        chip(i18n.t("notifications.sending_to").replace("{names}", &on.join(", ")), Tone::Good)
    };
    let text = |label: &str, kind: &'static str, placeholder: &'static str, required: bool, value: &str, set: fn(&mut Service, String)| {
        let error = (*tried && required && form.enabled && value.trim().is_empty()).then(|| i18n.t("notifications.required"));
        let autocomplete = if kind == "password" { "new-password" } else { "off" };
        field(i18n.t(label), None, error, html! {
            <input type={kind} class="input" {autocomplete} autocapitalize="none" {placeholder} value={value.to_string()} oninput={form.typed(set)} />
        })
    };
    let fields = match form.platform.as_str() {
        "ntfy" => html! {
            <>
                { text("notifications.ntfy_server_url", "text", "https://ntfy.sh", true, &form.ntfy_server, |f, v| f.ntfy_server = v) }
                { text("notifications.ntfy_topic", "text", "my-podcasts", true, &form.ntfy_topic, |f, v| f.ntfy_topic = v) }
                <details class="pm-disclosure pm-span-2" open={!form.saved().ntfy_username.is_empty() || !form.saved().ntfy_token.is_empty()}>
                    <summary>{ i18n.t("notifications.ntfy_sign_in") }</summary>
                    <div class="pm-form-grid">
                        { text("notifications.ntfy_username", "text", "", false, &form.ntfy_username, |f, v| f.ntfy_username = v) }
                        { text("notifications.ntfy_password", "password", "", false, &form.ntfy_password, |f, v| f.ntfy_password = v) }
                        <div class="pm-span-2">
                            { text("notifications.ntfy_access_token", "password", "tk_…", false, &form.ntfy_token, |f, v| f.ntfy_token = v) }
                        </div>
                    </div>
                </details>
            </>
        },
        "gotify" => html! {
            <>
                { text("notifications.gotify_server_url", "text", "https://gotify.example.com", true, &form.gotify_url, |f, v| f.gotify_url = v) }
                { text("notifications.gotify_app_token", "password", "", true, &form.gotify_token, |f, v| f.gotify_token = v) }
            </>
        },
        _ => html! {
            <>
                <div class="pm-span-2">
                    { text("notifications.http_endpoint_url", "text", "https://api.example.com/webhook", true, &form.http_url, |f, v| f.http_url = v) }
                </div>
                { text("notifications.token_authentication", "password", "", false, &form.http_token, |f, v| f.http_token = v) }
                <div class="pm-field">
                    <span class="pm-label">{ i18n.t("notifications.http_method") }</span>
                    { segments(&i18n.t("notifications.http_method"), &[("POST", "POST".to_string()), ("GET", "GET".to_string())],
                        &form.http_method, form.set(|f, v| f.http_method = v)) }
                </div>
            </>
        },
    };
    let onsubmit = on_save.reform(|e: SubmitEvent| e.prevent_default());
    let can_test = form.saved().enabled && !form.changed();
    html! {
        <>
            <div class="st-form">
                <div class="st-choices">
                    { segments(&i18n.t("notifications.notification_platform"), &platforms, &form.platform, on_platform) }
                    { status }
                </div>
            </div>
            { switch_row(i18n.t("notifications.enable_notifications"), Some(i18n.t("notifications.enable_about")), form.enabled, *busy,
                form.set(|f, on| f.enabled = on)) }
            <form class="st-form" {onsubmit}>
                <div class="pm-form-grid">{ fields }</div>
                <button type="submit" hidden=true></button>
                if can_test {
                    <div>
                        <button type="button" class="pm-btn pm-btn--sm" onclick={on_test} disabled={*busy}>
                            <i class="ph ph-paper-plane-tilt"></i>{ i18n.t("notifications.send_test_notification") }
                        </button>
                    </div>
                }
            </form>
            { save_bar(&i18n, &form, *busy, on_save) }
        </>
    }
}
