// Admin: Chromecast and UPnP/DLNA devices, which then appear among everyone's remote devices.

use crate::components::context::{AppState, NotificationState};
use crate::components::i18n::use_translation;
use crate::components::modal::{ConfirmModal, Modal, ModalSize};
use crate::components::remote_devices::device_icon;
use crate::requests::notify::{toast_error, toast_info};
use crate::requests::setting_reqs::{
    call_add_cast_device, call_add_trusted_network, call_get_cast, call_remove_cast_device, call_search_cast, call_update_cast,
    CastDevice, CastSettings, TrustSuggestion,
};
use gloo_timers::callback::Interval;
use serde_json::{json, Value};
use wasm_bindgen_futures::spawn_local;
use web_sys::HtmlInputElement;
use yew::prelude::*;
use yewdux::prelude::*;

fn failed(message: impl ToString) {
    toast_error(&Dispatch::<NotificationState>::global(), message.to_string());
}

fn done(message: String) {
    toast_info(&Dispatch::<NotificationState>::global(), message);
}

fn input_value(e: &InputEvent) -> String {
    e.target_unchecked_into::<HtmlInputElement>().value()
}

/// What to do after trusting a network.
#[derive(Clone, PartialEq)]
enum Then {
    Search,
    Add,
}

fn toggle(checked: bool, disabled: bool, label: String, onchange: Callback<bool>) -> Html {
    html! {
        <label class="toggle">
            <input type="checkbox" {checked} {disabled} aria-label={label} onclick={onchange.reform(move |_: MouseEvent| !checked)} />
            <span class="toggle-track"><span class="toggle-thumb"></span></span>
        </label>
    }
}

#[function_component(CastSection)]
pub fn cast_section() -> Html {
    let (i18n, _) = use_translation();
    let (state, _) = use_store::<AppState>();
    let auth = state.auth_details.as_ref().and_then(|a| a.api_key.clone().map(|k| (a.server_name.clone(), k)));

    let settings = use_state(|| None::<CastSettings>);
    let searching = use_state(|| false);
    let busy = use_state(|| false);
    // Counts changes, so a look that began before one can't undo it on the page.
    let changes = use_mut_ref(|| 0u32);
    let address = use_state(String::new);
    let add_error = use_state(|| None::<(String, Vec<TrustSuggestion>)>);
    let server_url = use_state(|| None::<String>);
    let renaming = use_state(|| None::<CastDevice>);
    let removing = use_state(|| None::<CastDevice>);

    // Devices come and go, so the page follows along.
    {
        let (settings, auth, changes) = (settings.clone(), auth.clone(), changes.clone());
        use_effect_with(auth.clone(), move |_| {
            let load = move |quiet: bool| {
                let Some((server, key)) = auth.clone() else { return };
                let (settings, changes, before) = (settings.clone(), changes.clone(), *changes.borrow());
                spawn_local(async move {
                    match call_get_cast(&server, &key).await {
                        Ok(s) if *changes.borrow() == before => settings.set(Some(s)),
                        Ok(_) => {}
                        Err(e) if !quiet => failed(e),
                        Err(_) => {}
                    }
                });
            };
            load(false);
            let every = Interval::new(5000, move || load(true));
            move || drop(every)
        });
    }

    // Any change the server answers with the new settings.
    let update = {
        let (settings, auth, busy, changes) = (settings.clone(), auth.clone(), busy.clone(), changes.clone());
        Callback::from(move |(path, change, message): (String, Value, Option<String>)| {
            let Some((server, key)) = auth.clone() else { return };
            let (settings, busy, changes) = (settings.clone(), busy.clone(), changes.clone());
            busy.set(true);
            *changes.borrow_mut() += 1;
            spawn_local(async move {
                match call_update_cast(&server, &key, &path, &change).await {
                    Ok(s) => {
                        *changes.borrow_mut() += 1;
                        settings.set(Some(s));
                        if let Some(message) = message {
                            done(message);
                        }
                    }
                    Err(e) => failed(e),
                }
                busy.set(false);
            });
        })
    };
    let search = {
        let (settings, auth, searching) = (settings.clone(), auth.clone(), searching.clone());
        Callback::from(move |_: ()| {
            let Some((server, key)) = auth.clone() else { return };
            let (settings, searching) = (settings.clone(), searching.clone());
            searching.set(true);
            spawn_local(async move {
                match call_search_cast(&server, &key).await {
                    Ok(s) => settings.set(Some(s)),
                    Err(e) => failed(e),
                }
                searching.set(false);
            });
        })
    };
    let add = {
        let (settings, auth, busy, address, add_error) = (settings.clone(), auth.clone(), busy.clone(), address.clone(), add_error.clone());
        let added = i18n.t("cast.added");
        Callback::from(move |_: ()| {
            let Some((server, key)) = auth.clone() else { return };
            let (settings, busy, address, add_error, added) = (settings.clone(), busy.clone(), address.clone(), add_error.clone(), added.clone());
            busy.set(true);
            add_error.set(None);
            spawn_local(async move {
                match call_add_cast_device(&server, &key, address.trim()).await {
                    Ok(r) => match r.error {
                        Some(code) => add_error.set(Some((code, r.suggestions))),
                        None => {
                            address.set(String::new());
                            done(added);
                            if let Ok(s) = call_get_cast(&server, &key).await {
                                settings.set(Some(s));
                            }
                        }
                    },
                    Err(e) => failed(e),
                }
                busy.set(false);
            });
        })
    };
    let trust = {
        let (auth, search, add) = (auth.clone(), search.clone(), add.clone());
        let label = i18n.t("cast.title");
        Callback::from(move |(value, then): (String, Then)| {
            let Some((server, key)) = auth.clone() else { return };
            let (search, add, label) = (search.clone(), add.clone(), label.clone());
            spawn_local(async move {
                match call_add_trusted_network(&server, &key, &value, Some(&label)).await {
                    Ok(_) if then == Then::Add => add.emit(()),
                    Ok(_) => search.emit(()),
                    Err(e) => failed(e),
                }
            });
        })
    };
    let remove = {
        let (settings, auth) = (settings.clone(), auth.clone());
        let (busy, removing, changes) = (busy.clone(), removing.clone(), changes.clone());
        Callback::from(move |id: i32| {
            let Some((server, key)) = auth.clone() else { return };
            let (settings, busy, removing, changes) = (settings.clone(), busy.clone(), removing.clone(), changes.clone());
            busy.set(true);
            *changes.borrow_mut() += 1;
            spawn_local(async move {
                match call_remove_cast_device(&server, &key, id).await {
                    Ok(s) => {
                        *changes.borrow_mut() += 1;
                        settings.set(Some(s));
                    }
                    Err(e) => failed(e),
                }
                busy.set(false);
                removing.set(None);
            });
        })
    };

    let Some(s) = (*settings).clone() else {
        return html! { <div class="settings-row"><div class="settings-row-desc"><i class="ph ph-spinner animate-spin"></i></div></div> };
    };

    let trust_buttons = |suggestions: &[TrustSuggestion], then: Then| -> Html {
        suggestions
            .iter()
            .map(|t| {
                let (trust, value, then) = (trust.clone(), t.value.clone(), then.clone());
                let onclick = Callback::from(move |_: MouseEvent| trust.emit((value.clone(), then.clone())));
                html! {
                    <button type="button" class="btn btn-ghost" {onclick}>
                        <i class="ph ph-shield-plus"></i>{ i18n.t("cast.trust").replace("{value}", &t.value) }
                    </button>
                }
            })
            .collect()
    };

    let device_row = |d: &CastDevice| -> Html {
        let status = match d {
            d if !d.enabled => "cast.turned_off",
            d if d.online => "cast.online",
            _ => "cast.not_answering",
        };
        let kind = if d.kind == "cast" { "Chromecast".to_string() } else { i18n.t("cast.kind_upnp") };
        let desc = [Some(kind), d.model.clone().filter(|m| *m != d.name), Some(device_address(&d.address))].into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let rename = {
            let (renaming, d) = (renaming.clone(), d.clone());
            Callback::from(move |_: MouseEvent| renaming.set(Some(d.clone())))
        };
        let onremove = {
            let (removing, d) = (removing.clone(), d.clone());
            Callback::from(move |_: MouseEvent| removing.set(Some(d.clone())))
        };
        let onchange = {
            let (update, id) = (update.clone(), d.id);
            Callback::from(move |on: bool| update.emit((format!("/devices/{id}"), json!({ "enabled": on }), None)))
        };
        html! {
            <div class="settings-row" key={d.id}>
                <div class="tn-entry">
                    <i class={classes!(device_icon(if d.video { "tv" } else { "speaker" }), "tn-entry-icon")}></i>
                    <div style="min-width:0">
                        <div class="settings-row-label">{ &d.name }<span class={classes!("tn-chip", "cast-status", (d.enabled && d.online).then_some("tn-chip-ok"))}>{ i18n.t(status) }</span></div>
                        <div class="settings-row-desc cast-desc">{ desc }</div>
                    </div>
                </div>
                <div class="settings-row-control">
                    <button type="button" class="iconbtn" title={i18n.t("cast.rename")} aria-label={i18n.t("cast.rename")} onclick={rename}><i class="ph ph-pencil-simple"></i></button>
                    <button type="button" class="iconbtn" title={i18n.t("cast.remove")} aria-label={i18n.t("cast.remove")} onclick={onremove}><i class="ph ph-trash"></i></button>
                    { toggle(d.enabled, *busy, i18n.t("cast.use_device").replace("{name}", &d.name), onchange) }
                </div>
            </div>
        }
    };

    let on_enable = {
        let (update, search, searches) = (update.clone(), search.clone(), s.searches);
        Callback::from(move |on: bool| {
            update.emit((String::new(), json!({ "enabled": on }), None));
            // Turning it on starts a search; show that something happens.
            if on && searches {
                let search = search.clone();
                gloo_timers::callback::Timeout::new(600, move || search.emit(())).forget();
            }
        })
    };
    let shown_url = (*server_url).clone().unwrap_or_else(|| s.server_url.clone().unwrap_or_default());
    let on_save_url = {
        let (update, url, server_url, saved) = (update.clone(), shown_url.clone(), server_url.clone(), i18n.t("cast.saved"));
        Callback::from(move |e: SubmitEvent| {
            e.prevent_default();
            update.emit((String::new(), json!({ "server_url": url.trim() }), Some(saved.clone())));
            server_url.set(None);
        })
    };

    html! {
        <>
            <div class="settings-row"><div class="settings-row-desc tn-intro">{ i18n.t("cast.intro") }</div></div>
            <div class="settings-row">
                <div>
                    <div class="settings-row-label">{ i18n.t("cast.enable") }</div>
                    <div class="settings-row-desc">{ i18n.t("cast.enable_desc") }</div>
                </div>
                <div class="settings-row-control">{ toggle(s.enabled, *busy, i18n.t("cast.enable"), on_enable) }</div>
            </div>
            if s.enabled {
                <div class="settings-subsection-title cast-title">
                    <span>{ i18n.t("cast.devices") }</span>
                    if s.searches {
                        <button type="button" class="btn btn-ghost" disabled={*searching} onclick={search.reform(|_: MouseEvent| ())}>
                            <i class={classes!("ph", if *searching { "ph-spinner animate-spin" } else { "ph-magnifying-glass" })}></i>
                            { i18n.t(if *searching { "cast.searching" } else { "cast.search" }) }
                        </button>
                    }
                </div>
                if s.devices.is_empty() {
                    <div class="settings-row"><div class="settings-row-desc">{ i18n.t("cast.no_devices") }</div></div>
                }
                { for s.devices.iter().map(device_row) }
                if !s.blocked.is_empty() {
                    <div class="settings-subsection-title">{ i18n.t("cast.blocked_title") }</div>
                    <div class="settings-row"><div class="settings-row-desc">{ i18n.t("cast.blocked_desc") }</div></div>
                    { for s.blocked.iter().map(|b| html! {
                        <div class="settings-row">
                            <div>
                                <div class="settings-row-label">{ b.name.clone().unwrap_or_else(|| i18n.t("cast.kind_upnp")) }</div>
                                <div class="settings-row-desc cast-desc">{ device_address(&b.address) }</div>
                            </div>
                            <div class="settings-row-control tn-suggestion-buttons">{ trust_buttons(&b.suggestions, Then::Search) }</div>
                        </div>
                    }) }
                }
                <div class="settings-subsection-title">{ i18n.t("cast.add_title") }</div>
                <div class="tn-block">
                    <div class="settings-row-desc">{ i18n.t("cast.add_desc") }</div>
                    <form class="tn-form" onsubmit={add.reform(|e: SubmitEvent| e.prevent_default())}>
                        <input class="input tn-grow" value={(*address).clone()} placeholder={i18n.t("cast.add_placeholder")} aria-label={i18n.t("cast.add_title")}
                            oninput={let address = address.clone(); Callback::from(move |e: InputEvent| address.set(input_value(&e)))} />
                        <button class="btn btn-primary" disabled={*busy || address.trim().is_empty()}>
                            <i class={classes!("ph", if *busy { "ph-spinner animate-spin" } else { "ph-plus" })}></i>{ i18n.t("cast.add") }
                        </button>
                    </form>
                    if let Some((code, suggestions)) = &*add_error {
                        <div class="tn-error">{ i18n.t(match code.as_str() {
                            "not_trusted" => "cast.error_not_trusted",
                            "not_found" => "cast.error_not_found",
                            _ => "cast.error_invalid",
                        }) }</div>
                        if !suggestions.is_empty() {
                            <div class="tn-suggestion-buttons">{ trust_buttons(suggestions, Then::Add) }</div>
                        }
                    }
                </div>
                <div class="settings-subsection-title">{ i18n.t("cast.users_title") }</div>
                <div class="settings-row"><div class="settings-row-desc">{ i18n.t("cast.users_desc") }</div></div>
                { for s.users.iter().map(|u| {
                    let (update, id) = (update.clone(), u.user_id);
                    let onchange = Callback::from(move |allowed: bool| update.emit((format!("/users/{id}"), json!({ "allowed": allowed }), None)));
                    html! {
                        <div class="settings-row" key={u.user_id}>
                            <div>
                                <div class="settings-row-label">{ &u.username }</div>
                                if u.is_admin { <div class="settings-row-desc">{ i18n.t("cast.user_admin") }</div> }
                            </div>
                            <div class="settings-row-control">{ toggle(u.allowed, *busy || u.is_admin, u.username.clone(), onchange) }</div>
                        </div>
                    }
                }) }
                <div class="settings-subsection-title">{ i18n.t("cast.server_title") }</div>
                <div class="tn-block">
                    <div class="settings-row-desc">{ i18n.t("cast.server_desc") }</div>
                    <form class="tn-form" onsubmit={on_save_url}>
                        <input class="input tn-grow" value={shown_url} aria-label={i18n.t("cast.server_title")}
                            placeholder={s.detected_url.clone().unwrap_or_else(|| "http://192.168.1.10:8040".into())}
                            oninput={let server_url = server_url.clone(); Callback::from(move |e: InputEvent| server_url.set(Some(input_value(&e))))} />
                        <button class="btn btn-primary" disabled={*busy || server_url.is_none()}>{ i18n.t("cast.save") }</button>
                    </form>
                    if s.server_url.is_none() {
                        <div class={classes!("settings-row-desc", s.detected_url.is_none().then_some("tn-caution"))}>
                            { match &s.detected_url {
                                Some(url) => html! { i18n.t("cast.server_detected").replace("{url}", url) },
                                None => html! { <><i class="ph ph-warning"></i>{ i18n.t("cast.server_unknown") }</> },
                            } }
                        </div>
                    }
                </div>
            }
            if let Some(d) = &*renaming {
                <RenameDevice device={d.clone()}
                    on_close={let renaming = renaming.clone(); Callback::from(move |_: ()| renaming.set(None))}
                    on_rename={let (renaming, id) = (renaming.clone(), d.id); Callback::from(move |name: String| {
                        renaming.set(None);
                        update.emit((format!("/devices/{id}"), json!({ "name": name }), None));
                    })} />
            }
            if let Some(d) = &*removing {
                <ConfirmModal
                    title={i18n.t("cast.remove")}
                    message={Some(AttrValue::from(i18n.t("cast.remove_confirm").replace("{name}", &d.name)))}
                    confirm_label={i18n.t("cast.remove")}
                    danger={true}
                    busy={*busy}
                    on_confirm={let id = d.id; remove.reform(move |_: ()| id)}
                    on_close={let removing = removing.clone(); Callback::from(move |_: ()| removing.set(None))}
                />
            }
        </>
    }
}

#[derive(Properties, PartialEq)]
struct RenameDeviceProps {
    device: CastDevice,
    /// The new name; empty for the device's own.
    on_rename: Callback<String>,
    on_close: Callback<()>,
}

#[function_component(RenameDevice)]
fn rename_device(props: &RenameDeviceProps) -> Html {
    let (i18n, _) = use_translation();
    let name = use_state(|| props.device.name.clone());
    let field = use_node_ref();
    {
        let field = field.clone();
        use_effect_with((), move |_| {
            if let Some(input) = field.cast::<HtmlInputElement>() {
                let _ = input.focus();
                input.select();
            }
        });
    }
    let onsubmit = {
        let (name, own, on_rename) = (name.clone(), props.device.own_name.clone(), props.on_rename.clone());
        Callback::from(move |e: SubmitEvent| {
            e.prevent_default();
            on_rename.emit(if name.trim() == own { String::new() } else { name.trim().to_string() });
        })
    };
    let label = i18n.t("cast.rename_prompt").replace("{name}", &props.device.own_name);
    let footer = html! {
        <>
            <button type="button" class="pm-btn pm-btn--ghost" onclick={props.on_close.reform(|_: MouseEvent| ())}>{ i18n.t("common.cancel") }</button>
            <button type="submit" form="cast-rename" class="pm-btn pm-btn--primary">{ i18n.t("cast.rename") }</button>
        </>
    };
    html! {
        <Modal title={i18n.t("cast.rename")} icon={Some(AttrValue::from("ph-pencil-simple"))} size={ModalSize::Sm} on_close={props.on_close.clone()} footer={Some(footer)}>
            <form id="cast-rename" {onsubmit}>
                <label class="pm-field">
                    <span class="pm-text">{ label }</span>
                    <input ref={field} class="pm-input" type="text" maxlength="100" value={(*name).clone()} placeholder={props.device.own_name.clone()}
                        oninput={Callback::from(move |e: InputEvent| name.set(input_value(&e)))} />
                </label>
            </form>
        </Modal>
    }
}

/// `http://192.168.1.20:1400/xml/desc.xml` and `192.168.1.20:8009` → `192.168.1.20`.
fn device_address(address: &str) -> String {
    let rest = address.split_once("://").map_or(address, |(_, r)| r);
    let host = rest.split('/').next().unwrap_or(rest);
    host.rsplit_once(':').map_or(host, |(h, _)| h).to_string()
}
