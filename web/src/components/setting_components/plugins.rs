// Plugins: outside programs that use PinePods for a user, with a token of their own. Users make
// and revoke theirs; admins turn the whole thing on and see everyone's.

use crate::components::context::AppState;
use crate::components::i18n::{use_translation, Translations};
use crate::components::modal::{ConfirmModal, CopyField, Modal};
use crate::components::plugin_ui::{load_interfaces, use_interfaces};
use crate::components::setting_components::plugin_settings::{connection_chip, status_line, PluginSettings};
use crate::requests::notify::toast_error;
use crate::requests::plugin_req::{
    call_create_plugin, call_get_plugin_admin, call_get_plugins, call_revoke_plugin, call_set_plugins_enabled, Plugin, PluginAdmin,
    PluginInterface,
};
use wasm_bindgen_futures::spawn_local;
use web_sys::HtmlInputElement;
use yew::prelude::*;
use yewdux::prelude::*;

/// What a plugin can be allowed, with the translation keys of its name and explanation.
const SCOPES: [(&str, &str, &str); 5] = [
    ("devices", "plugins.scope_devices", "plugins.scope_devices_desc"),
    ("playback", "plugins.scope_playback", "plugins.scope_playback_desc"),
    ("progress", "plugins.scope_progress", "plugins.scope_progress_desc"),
    ("queue", "plugins.scope_queue", "plugins.scope_queue_desc"),
    ("interface", "plugins.scope_interface", "plugins.scope_interface_desc"),
];

/// Where plugins other people made are listed. Only ever linked to, never asked for anything.
const STORE: &str = "https://www.pinepods.online/plugins";

fn store_link(i18n: &Translations, class: &'static str) -> Html {
    html! {
        <a class={classes!("btn", class)} href={STORE} target="_blank" rel="noopener noreferrer">
            <i class="ph ph-arrow-square-out"></i>{ i18n.t("plugins.browse") }
        </a>
    }
}

fn failed(message: impl ToString) {
    toast_error(&Dispatch::global(), message.to_string());
}

fn auth_of(state: &AppState) -> Option<(String, String)> {
    state.auth_details.as_ref().and_then(|a| a.api_key.clone().map(|k| (a.server_name.clone(), k)))
}

/// A server time as a date, the way the browser writes them.
fn date_text(time: &str) -> String {
    let date = js_sys::Date::new(&time.into());
    date.to_locale_date_string("default", &js_sys::Object::new()).into()
}

/// A plugin and its revoke button. `owner` says whose it is; `interface` is what it says of
/// itself, and `open` shows its settings.
fn plugin_row(i18n: &Translations, plugin: &Plugin, owner: bool, revoke: &Callback<Plugin>, interface: Option<&PluginInterface>, open: Option<&Callback<i32>>) -> Html {
    let scopes = SCOPES
        .iter()
        .filter(|(id, ..)| plugin.scopes.iter().any(|s| s == id))
        .map(|(_, name, _)| i18n.t(name))
        .collect::<Vec<_>>()
        .join(" · ");
    let seen = match &plugin.last_seen {
        Some(t) => i18n.t("plugins.last_seen").replace("{date}", &date_text(t)),
        None => i18n.t("plugins.never_seen"),
    };
    let created = i18n.t("plugins.created").replace("{date}", &date_text(&plugin.created));
    let onclick = {
        let (revoke, plugin) = (revoke.clone(), plugin.clone());
        Callback::from(move |_: MouseEvent| revoke.emit(plugin.clone()))
    };
    let connected = interface.is_some_and(|i| i.connected);
    let open = open.filter(|_| interface.is_some_and(|i| i.has_settings || i.actions_for("settings").next().is_some())).map(|open| {
        let (open, id) = (open.clone(), plugin.id);
        Callback::from(move |_: MouseEvent| open.emit(id))
    });
    html! {
        <div class="settings-row" key={plugin.id}>
            <div class="tn-entry">
                <i class="ph ph-plugs-connected tn-entry-icon plugin-icon"></i>
                <div style="min-width:0">
                    <div class="settings-row-label plugin-name">
                        <span>{ &plugin.name }</span>
                        if let Some(i) = interface { { connection_chip(i18n, i) } }
                        if owner { <span class="tn-chip">{ &plugin.username }</span> }
                    </div>
                    if let Some(i) = interface {
                        if let Some(about) = &i.description { <div class="settings-row-desc plugin-about">{ about }</div> }
                        { status_line(i) }
                    }
                    <div class="settings-row-desc">{ scopes }</div>
                    if !connected {
                        <div class="settings-row-desc">{ format!("{created} · {seen}") }</div>
                    }
                </div>
            </div>
            <div class="settings-row-control">
                if let Some(open) = open {
                    <button type="button" class="btn btn-secondary" onclick={open}>
                        <i class="ph ph-sliders-horizontal"></i>{ i18n.t("plugins.settings") }
                    </button>
                }
                <button type="button" class="btn btn-ghost" {onclick}>
                    <i class="ph ph-trash"></i>{ i18n.t("plugins.revoke") }
                </button>
            </div>
        </div>
    }
}

#[derive(Properties, PartialEq)]
struct RevokePluginProps {
    plugin: Plugin,
    on_revoked: Callback<()>,
    on_close: Callback<()>,
}

#[function_component(RevokePlugin)]
fn revoke_plugin(props: &RevokePluginProps) -> Html {
    let (i18n, _) = use_translation();
    let (state, _) = use_store::<AppState>();
    let busy = use_state(|| false);
    let on_confirm = {
        let (auth, busy, id) = (auth_of(&state), busy.clone(), props.plugin.id);
        let (on_revoked, on_close) = (props.on_revoked.clone(), props.on_close.clone());
        Callback::from(move |_: ()| {
            let Some((server, key)) = auth.clone() else { return };
            let (busy, on_revoked, on_close) = (busy.clone(), on_revoked.clone(), on_close.clone());
            busy.set(true);
            spawn_local(async move {
                match call_revoke_plugin(&server, &key, id).await {
                    Ok(_) => on_revoked.emit(()),
                    Err(e) => failed(e),
                }
                on_close.emit(());
            });
        })
    };
    html! {
        <ConfirmModal
            title={i18n.t("plugins.revoke_title")}
            message={Some(AttrValue::from(i18n.t("plugins.revoke_confirm").replace("{name}", &props.plugin.name)))}
            confirm_label={i18n.t("plugins.revoke")}
            danger={true}
            busy={*busy}
            {on_confirm}
            on_close={props.on_close.clone()}
        />
    }
}

/// A user's own plugins. Only shown while plugins are on.
#[function_component(PluginsSection)]
pub fn plugins_section() -> Html {
    let (i18n, _) = use_translation();
    let (state, _) = use_store::<AppState>();
    let auth = auth_of(&state);

    let plugins = use_state(|| None::<Vec<Plugin>>);
    let reload = use_state(|| 0u32);
    let creating = use_state(|| false);
    let revoking = use_state(|| None::<Plugin>);
    let interfaces = use_interfaces();
    let opened = use_state(|| None::<i32>);

    {
        let plugins = plugins.clone();
        use_effect_with((auth, *reload), move |(auth, _)| {
            load_interfaces(true);
            if let Some((server, key)) = auth.clone() {
                spawn_local(async move {
                    match call_get_plugins(&server, &key).await {
                        Ok(list) => plugins.set(Some(list.plugins)),
                        Err(e) => failed(e),
                    }
                });
            }
        });
    }
    let changed = {
        let reload = reload.clone();
        Callback::from(move |_: ()| reload.set(*reload + 1))
    };
    let ask_revoke = {
        let revoking = revoking.clone();
        Callback::from(move |p: Plugin| revoking.set(Some(p)))
    };

    let open = {
        let opened = opened.clone();
        Callback::from(move |id: i32| opened.set(Some(id)))
    };

    html! {
        <>
            <div class="settings-row">
                <div class="settings-row-desc tn-intro">{ i18n.t("plugins.intro") }</div>
                <div class="settings-row-control">
                    if plugins.as_ref().is_some_and(|p| !p.is_empty()) {
                        { store_link(&i18n, "btn-ghost") }
                        <button type="button" class="btn btn-ghost" onclick={changed.reform(|_: MouseEvent| ())} title={i18n.t("plugins.refresh")} aria-label={i18n.t("plugins.refresh")}>
                            <i class="ph ph-arrows-clockwise"></i>
                        </button>
                    }
                    <button type="button" class="btn btn-secondary" onclick={let creating = creating.clone(); Callback::from(move |_: MouseEvent| creating.set(true))}>
                        <i class="ph ph-plus"></i>{ i18n.t("plugins.create") }
                    </button>
                </div>
            </div>
            if let Some(list) = &*plugins {
                if list.is_empty() {
                    <div class="plugin-none">
                        <i class="ph ph-plugs"></i>
                        <div class="settings-row-label">{ i18n.t("plugins.none") }</div>
                        <div class="settings-row-desc">{ i18n.t("plugins.none_desc") }</div>
                        { store_link(&i18n, "btn-secondary") }
                    </div>
                }
                { for list.iter().map(|p| plugin_row(&i18n, p, false, &ask_revoke, interfaces.iter().find(|i| i.id == p.id), Some(&open))) }
            }
            if let Some(plugin) = opened.and_then(|id| interfaces.iter().find(|i| i.id == id)) {
                <PluginSettings key={plugin.id} plugin={plugin.clone()} on_close={let opened = opened.clone(); Callback::from(move |_: ()| opened.set(None))} />
            }
            if *creating {
                <CreatePlugin on_created={changed.clone()} on_close={let creating = creating.clone(); Callback::from(move |_: ()| creating.set(false))} />
            }
            if let Some(p) = &*revoking {
                <RevokePlugin plugin={p.clone()} on_revoked={changed} on_close={let revoking = revoking.clone(); Callback::from(move |_: ()| revoking.set(None))} />
            }
        </>
    }
}

#[derive(Properties, PartialEq)]
struct CreatePluginProps {
    on_created: Callback<()>,
    on_close: Callback<()>,
}

/// Asks for a name and scopes, then shows the token, which exists nowhere else.
#[function_component(CreatePlugin)]
fn create_plugin(props: &CreatePluginProps) -> Html {
    let (i18n, _) = use_translation();
    let (state, _) = use_store::<AppState>();
    let name = use_state(String::new);
    let scopes = use_state(Vec::<&'static str>::new);
    let busy = use_state(|| false);
    let error = use_state(|| None::<String>);
    let token = use_state(|| None::<String>);
    let field = use_node_ref();
    {
        let field = field.clone();
        use_effect_with((), move |_| {
            if let Some(input) = field.cast::<HtmlInputElement>() {
                let _ = input.focus();
            }
        });
    }
    let close = props.on_close.reform(|_: MouseEvent| ());

    if let Some(token) = &*token {
        return html! {
            <Modal
                title={i18n.t("plugins.created_title")}
                subtitle={Some(AttrValue::from(name.trim().to_string()))}
                icon={Some(AttrValue::Static("ph-plugs-connected"))}
                on_close={props.on_close.clone()}
                dismissible={false}
                footer={html! {
                    <button type="button" class="pm-btn pm-btn--primary" onclick={close}>
                        <i class="ph ph-check"></i>{ i18n.t("plugins.done") }
                    </button>
                }}
            >
                <div class="pm-callout pm-callout--warn">
                    <i class="ph ph-warning"></i>
                    <span>{ i18n.t("plugins.token_once") }</span>
                </div>
                <CopyField value={token.clone()} label={Some(AttrValue::from(i18n.t("plugins.token")))} />
            </Modal>
        };
    }

    let onsubmit = {
        let (auth, name, scopes) = (auth_of(&state), name.clone(), scopes.clone());
        let (busy, error, token, on_created) = (busy.clone(), error.clone(), token.clone(), props.on_created.clone());
        Callback::from(move |e: SubmitEvent| {
            e.prevent_default();
            let Some((server, key)) = auth.clone() else { return };
            let (name, scopes) = (name.trim().to_string(), (*scopes).clone());
            let (busy, error, token, on_created) = (busy.clone(), error.clone(), token.clone(), on_created.clone());
            busy.set(true);
            error.set(None);
            spawn_local(async move {
                match call_create_plugin(&server, &key, &name, &scopes).await {
                    Ok(created) => {
                        token.set(Some(created.token));
                        on_created.emit(());
                    }
                    Err(e) => error.set(Some(e.to_string())),
                }
                busy.set(false);
            });
        })
    };
    let scope_box = |(id, title, desc): (&'static str, &'static str, &'static str)| {
        let checked = scopes.contains(&id);
        let onchange = {
            let scopes = scopes.clone();
            Callback::from(move |_: Event| {
                let mut now: Vec<_> = scopes.iter().copied().filter(|s| *s != id).collect();
                if !checked {
                    now.push(id);
                }
                scopes.set(now);
            })
        };
        html! {
            <label class="pm-check" key={id}>
                <input type="checkbox" {checked} {onchange} />
                <span>{ i18n.t(title) }<small>{ i18n.t(desc) }</small></span>
            </label>
        }
    };
    let ready = !*busy && !name.trim().is_empty() && !scopes.is_empty();
    let footer = html! {
        <>
            <button type="button" class="pm-btn pm-btn--ghost" onclick={close}>{ i18n.t("common.cancel") }</button>
            <button type="submit" form="plugin-create" class="pm-btn pm-btn--primary" disabled={!ready}>
                if *busy { <i class="ph ph-spinner animate-spin"></i> }
                { i18n.t("plugins.create") }
            </button>
        </>
    };
    html! {
        <Modal title={i18n.t("plugins.create")} icon={Some(AttrValue::Static("ph-plugs-connected"))} on_close={props.on_close.clone()} dismissible={!*busy} footer={Some(footer)}>
            <form id="plugin-create" class="pm-stack" {onsubmit}>
                <label class="pm-field">
                    <span class="pm-label">{ i18n.t("plugins.name") }</span>
                    <input ref={field} class="pm-input" type="text" maxlength="64" autocomplete="off" value={(*name).clone()}
                        placeholder={i18n.t("plugins.name_placeholder")}
                        oninput={let name = name.clone(); Callback::from(move |e: InputEvent| name.set(e.target_unchecked_into::<HtmlInputElement>().value()))} />
                </label>
                <span class="pm-label">{ i18n.t("plugins.scopes") }</span>
                { for SCOPES.into_iter().map(scope_box) }
                if let Some(error) = &*error {
                    <div class="tn-error">{ error }</div>
                }
            </form>
        </Modal>
    }
}

/// The admin's switch, and everyone's plugins.
#[function_component(PluginAdminSection)]
pub fn plugin_admin_section() -> Html {
    let (i18n, _) = use_translation();
    let (state, dispatch) = use_store::<AppState>();
    let auth = auth_of(&state);

    let settings = use_state(|| None::<PluginAdmin>);
    let reload = use_state(|| 0u32);
    let busy = use_state(|| false);
    let revoking = use_state(|| None::<Plugin>);

    {
        let settings = settings.clone();
        use_effect_with((auth.clone(), *reload), move |(auth, _)| {
            if let Some((server, key)) = auth.clone() {
                spawn_local(async move {
                    match call_get_plugin_admin(&server, &key).await {
                        Ok(s) => settings.set(Some(s)),
                        Err(e) => failed(e),
                    }
                });
            }
        });
    }
    let Some(s) = (*settings).clone() else {
        return html! { <div class="settings-row"><div class="settings-row-desc"><i class="ph ph-spinner animate-spin"></i></div></div> };
    };

    let onclick = {
        let (settings, busy, enabled) = (settings.clone(), busy.clone(), !s.enabled);
        Callback::from(move |_: MouseEvent| {
            let Some((server, key)) = auth.clone() else { return };
            let (settings, busy, dispatch) = (settings.clone(), busy.clone(), dispatch.clone());
            busy.set(true);
            spawn_local(async move {
                match call_set_plugins_enabled(&server, &key, enabled).await {
                    Ok(s) => {
                        // The page where plugins are made comes and goes with it.
                        dispatch.reduce_mut(|state| {
                            if let Some(details) = state.server_details.as_mut() {
                                details.plugins_enabled = s.enabled;
                            }
                            state.store_app_state();
                        });
                        settings.set(Some(s));
                    }
                    Err(e) => failed(e),
                }
                busy.set(false);
            });
        })
    };
    let ask_revoke = {
        let revoking = revoking.clone();
        Callback::from(move |p: Plugin| revoking.set(Some(p)))
    };

    html! {
        <>
            <div class="settings-row">
                <div>
                    <div class="settings-row-label">{ i18n.t("plugins.enable") }</div>
                    <div class="settings-row-desc">{ i18n.t("plugins.enable_desc") }</div>
                </div>
                <div class="settings-row-control">
                    <label class="toggle">
                        <input type="checkbox" checked={s.enabled} disabled={*busy} aria-label={i18n.t("plugins.enable")} {onclick} />
                        <span class="toggle-track"><span class="toggle-thumb"></span></span>
                    </label>
                </div>
            </div>
            <div class="settings-row">
                <div class="settings-row-desc">{ i18n.t("plugins.browse_desc") }</div>
                <div class="settings-row-control">{ store_link(&i18n, "btn-ghost") }</div>
            </div>
            if s.enabled || !s.plugins.is_empty() {
                <div class="settings-subsection-title">{ i18n.t("plugins.everyones") }</div>
                if s.plugins.is_empty() {
                    <div class="settings-row"><div class="settings-row-desc">{ i18n.t("plugins.none") }</div></div>
                }
                { for s.plugins.iter().map(|p| plugin_row(&i18n, p, true, &ask_revoke, None, None)) }
            }
            if let Some(p) = &*revoking {
                <RevokePlugin plugin={p.clone()}
                    on_revoked={let reload = reload.clone(); Callback::from(move |_: ()| reload.set(*reload + 1))}
                    on_close={let revoking = revoking.clone(); Callback::from(move |_: ()| revoking.set(None))} />
            }
        </>
    }
}
