//! A plugin's own settings: a form drawn from what the plugin describes.

use crate::components::i18n::{use_translation, I18n};
use crate::components::modal::Modal;
use crate::components::plugin_ui::{icon_class, load_interfaces, request_action, use_running, Requested};
use crate::requests::notify::{toast_error, toast_success};
use crate::requests::plugin_req::{
    call_get_plugin_settings, call_save_plugin_settings, ActionTarget, PluginInterface, PluginSetting, SettingsRefused,
};
use crate::components::context::AppState;
use serde_json::{json, Value};
use std::collections::HashMap;
use wasm_bindgen_futures::spawn_local;
use web_sys::{HtmlInputElement, HtmlSelectElement};
use yew::prelude::*;
use yewdux::prelude::*;

/// What has been changed and not saved; `Null` clears a value.
type Changes = HashMap<String, Value>;

/// Whether it's connected, for the title of a plugin.
pub fn connection_chip(i18n: &I18n, plugin: &PluginInterface) -> Html {
    let (class, key) = if plugin.connected { ("tn-chip tn-chip-ok", "plugins.connected") } else { ("tn-chip plugin-chip-off", "plugins.not_connected") };
    html! { <span {class}>{ i18n.t(key) }</span> }
}

/// The line a plugin says about itself.
pub fn status_line(plugin: &PluginInterface) -> Html {
    let Some(status) = plugin.status.as_ref().filter(|s| !s.text.is_empty()) else { return html! {} };
    let (class, icon) = match status.state.as_str() {
        "error" => ("is-error", "ph-warning-circle"),
        "warning" => ("is-warning", "ph-warning"),
        _ => ("is-ok", "ph-check-circle"),
    };
    html! {
        <div class={classes!("plugin-status", class)}>
            <i class={classes!("ph", icon)} aria-hidden="true"></i><span>{ &status.text }</span>
        </div>
    }
}

/// A number as JSON, whole ones without a fraction.
pub fn number(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 9e15 { json!(n as i64) } else { json!(n) }
}

fn refusal(i18n: &I18n, code: &str, setting: Option<&PluginSetting>) -> String {
    match (code, setting.and_then(|s| s.min), setting.and_then(|s| s.max)) {
        ("required", ..) => i18n.t("plugins.error_required"),
        ("too_long", ..) => i18n.t("plugins.error_too_long"),
        ("out_of_range", Some(min), Some(max)) => {
            i18n.t("plugins.error_between").replace("{min}", &min.to_string()).replace("{max}", &max.to_string())
        }
        ("out_of_range", ..) => i18n.t("plugins.error_out_of_range"),
        _ => i18n.t("plugins.error_invalid"),
    }
}

#[derive(Properties, PartialEq)]
struct FieldProps {
    setting: PluginSetting,
    /// The unsaved value, if it was changed.
    changed: Option<Value>,
    error: Option<String>,
    /// The new value; none to leave it as it was.
    on_change: Callback<(String, Option<Value>)>,
}

/// One setting. Kinds this app doesn't know are left out.
#[function_component(Field)]
fn field(props: &FieldProps) -> Html {
    let (i18n, _) = use_translation();
    // A secret that is set can't be shown, only replaced.
    let replacing = use_state(|| false);
    let s = &props.setting;
    let id = format!("plugin-setting-{}", s.key);
    let (help_id, error_id) = (format!("{id}-help"), format!("{id}-error"));
    let now = props.changed.clone().or_else(|| s.value.clone()).unwrap_or(Value::Null);
    let change = {
        let (key, on_change) = (s.key.clone(), props.on_change.clone());
        move |value: Option<Value>| on_change.emit((key.clone(), value))
    };
    let described = match (&props.error, &s.help) {
        (Some(_), Some(_)) => Some(format!("{error_id} {help_id}")),
        (Some(_), None) => Some(error_id.clone()),
        (None, Some(_)) => Some(help_id.clone()),
        _ => None,
    };
    let invalid = props.error.is_some().to_string();
    let help = html! {
        <>
            if let Some(help) = &s.help { <span class="pm-hint" id={help_id}>{ help }</span> }
            if let Some(error) = &props.error {
                <span class="pm-error" id={error_id} role="alert"><i class="ph ph-warning-circle"></i>{ error }</span>
            }
        </>
    };
    let text_of = |v: &Value| match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    };

    let input = match s.kind.as_str() {
        "toggle" => {
            let checked = now.as_bool().unwrap_or(false);
            let onchange = Callback::from(move |_: Event| change(Some(json!(!checked))));
            return html! {
                <label class={classes!("plugin-toggle", props.error.is_some().then_some("has-error"))}>
                    <span class="pm-setting-text">
                        <span class="pm-label">{ &s.label }</span>
                        { help }
                    </span>
                    <span class="toggle">
                        <input {id} type="checkbox" {checked} {onchange} aria-invalid={invalid} aria-describedby={described} />
                        <span class="toggle-track"><span class="toggle-thumb"></span></span>
                    </span>
                </label>
            };
        }
        "text" => {
            let oninput = Callback::from(move |e: InputEvent| {
                let value = e.target_unchecked_into::<HtmlInputElement>().value();
                change(Some(json!(value)));
            });
            html! {
                <input {id} class="pm-input" type="text" maxlength="2000" autocomplete="off" autocapitalize="off" spellcheck="false" value={text_of(&now)}
                    placeholder={s.placeholder.clone()} {oninput} aria-invalid={invalid} aria-describedby={described} />
            }
        }
        "number" => {
            let oninput = Callback::from(move |e: InputEvent| {
                let input = e.target_unchecked_into::<HtmlInputElement>();
                let typed = input.value_as_number();
                change(Some(match input.validity().bad_input() {
                    // Kept as text, so that it isn't saved as "nothing".
                    true => json!(""),
                    false if typed.is_nan() => Value::Null,
                    false => number(typed),
                }));
            });
            // While something that isn't a number is typed, the field keeps what it shows.
            let value = (!now.is_string()).then(|| text_of(&now));
            html! {
                <input {id} class="pm-input" type="number" inputmode="decimal" {value}
                    min={s.min.map(|n| n.to_string())} max={s.max.map(|n| n.to_string())}
                    step={s.step.map_or("any".to_string(), |n| n.to_string())}
                    placeholder={s.placeholder.clone()} {oninput} aria-invalid={invalid} aria-describedby={described} />
            }
        }
        "select" => {
            let chosen = text_of(&now);
            let known = s.options.iter().any(|o| o.value == chosen);
            let onchange = Callback::from(move |e: Event| {
                let value = e.target_unchecked_into::<HtmlSelectElement>().value();
                change(Some(if value.is_empty() { Value::Null } else { json!(value) }));
            });
            html! {
                <select {id} class="select" {onchange} aria-invalid={invalid} aria-describedby={described}>
                    if !known || !s.required {
                        <option value="" selected={!known}>{ i18n.t("plugins.choose") }</option>
                    }
                    { for s.options.iter().map(|o| html! {
                        <option key={o.value.clone()} value={o.value.clone()} selected={o.value == chosen}>{ &o.label }</option>
                    }) }
                </select>
            }
        }
        "secret" => {
            let clearing = props.changed == Some(Value::Null);
            if s.is_set && !*replacing {
                let act = |value: Option<Value>, replace: bool| {
                    let (replacing, change) = (replacing.clone(), change.clone());
                    Callback::from(move |_: MouseEvent| {
                        replacing.set(replace);
                        change(value.clone());
                    })
                };
                html! {
                    <div class="plugin-secret" {id} role="group" aria-label={s.label.clone()}>
                        <span class="plugin-secret-state">
                            <i class={if clearing { "ph ph-trash" } else { "ph ph-lock-key" }} aria-hidden="true"></i>
                            { i18n.t(if clearing { "plugins.secret_clearing" } else { "plugins.secret_set" }) }
                        </span>
                        if clearing {
                            <button type="button" class="pm-btn pm-btn--sm" onclick={act(None, false)}>{ i18n.t("plugins.secret_keep") }</button>
                        } else {
                            <button type="button" class="pm-btn pm-btn--sm" onclick={act(None, true)}>{ i18n.t("plugins.secret_replace") }</button>
                            <button type="button" class="pm-btn pm-btn--sm pm-btn--ghost" onclick={act(Some(Value::Null), false)}>{ i18n.t("plugins.secret_clear") }</button>
                        }
                    </div>
                }
            } else {
                let oninput = {
                    let change = change.clone();
                    Callback::from(move |e: InputEvent| {
                        let value = e.target_unchecked_into::<HtmlInputElement>().value();
                        change((!value.is_empty()).then(|| json!(value)));
                    })
                };
                let keep = {
                    let replacing = replacing.clone();
                    Callback::from(move |_: MouseEvent| {
                        replacing.set(false);
                        change(None);
                    })
                };
                html! {
                    <div class="pm-inline plugin-secret-input">
                        <input {id} class="pm-input" type="password" maxlength="2000" autocomplete="new-password"
                            value={props.changed.as_ref().map(text_of).unwrap_or_default()}
                            placeholder={s.placeholder.clone()} {oninput} aria-invalid={invalid} aria-describedby={described} />
                        if s.is_set {
                            <button type="button" class="pm-btn pm-btn--sm pm-btn--ghost" onclick={keep}>{ i18n.t("plugins.secret_keep") }</button>
                        }
                    </div>
                }
            }
        }
        _ => return html! {},
    };
    html! {
        <div class={classes!("pm-field", props.error.is_some().then_some("has-error"))}>
            <label class="pm-label" for={format!("plugin-setting-{}", s.key)}>
                { &s.label }
                if !s.required { <span class="pm-label-note">{ format!(" ({})", i18n.t("plugins.optional")) }</span> }
            </label>
            { input }
            { help }
        </div>
    }
}

#[derive(Properties, PartialEq)]
pub struct PluginSettingsProps {
    pub plugin: PluginInterface,
    pub on_close: Callback<()>,
}

/// A plugin opened from the plugins page: how it's doing, its settings and its buttons.
#[function_component(PluginSettings)]
pub fn plugin_settings(props: &PluginSettingsProps) -> Html {
    let (i18n, _) = use_translation();
    let plugin = &props.plugin;
    let auth = use_selector(|s: &AppState| s.auth_details.as_ref().and_then(|a| Some((a.server_name.clone(), a.api_key.clone()?))));
    let settings = use_state(|| None::<Result<Vec<PluginSetting>, String>>);
    let changes = use_state(Changes::new);
    let errors = use_state(HashMap::<String, String>::new);
    let busy = use_state(|| false);
    // Another number starts the fields over, so a replaced secret is only "set" again.
    let round = use_state(|| 0u32);
    let running = use_running(plugin.id);
    let form = use_node_ref();
    {
        let (settings, auth, wanted) = (settings.clone(), auth.clone(), plugin.has_settings);
        use_effect_with(plugin.id, move |id| {
            let id = *id;
            if let (true, Some((server, key))) = (wanted, (*auth).clone()) {
                spawn_local(async move {
                    settings.set(Some(call_get_plugin_settings(&server, &key, id).await.map_err(|e| e.to_string())));
                });
            }
        });
    }
    {
        let form = form.clone();
        use_effect_with((*errors).clone(), move |_| {
            if let Some(first) = form.cast::<web_sys::Element>().and_then(|f| f.query_selector(".has-error").ok().flatten()) {
                first.scroll_into_view_with_bool(false);
            }
        });
    }

    let on_change = {
        let (changes, errors, settings) = (changes.clone(), errors.clone(), settings.clone());
        Callback::from(move |(key, value): (String, Option<Value>)| {
            let mut now = (*changes).clone();
            let stored = (*settings).as_ref().and_then(|s| s.as_ref().ok()).and_then(|s| s.iter().find(|s| s.key == key));
            let same = |v: &Value| {
                stored.is_some_and(|s| match s.value.as_ref().unwrap_or(&Value::Null) {
                    _ if s.kind == "secret" => false,
                    Value::Null if s.kind == "text" => v == "",
                    now => now == v,
                })
            };
            match value.filter(|v| !same(v)) {
                Some(value) => now.insert(key.clone(), value),
                None => now.remove(&key),
            };
            if errors.contains_key(&key) {
                let mut left = (*errors).clone();
                left.remove(&key);
                errors.set(left);
            }
            changes.set(now);
        })
    };
    let onsubmit = {
        let (settings, changes, errors, busy, round) = (settings.clone(), changes.clone(), errors.clone(), busy.clone(), round.clone());
        let (auth, i18n, id, name) = (auth.clone(), i18n.clone(), plugin.id, plugin.name.clone());
        Callback::from(move |e: SubmitEvent| {
            e.prevent_default();
            let (Some((server, key)), Some(Ok(known)), false) = ((*auth).clone(), (*settings).clone(), *busy) else { return };
            let values = (*changes).clone();
            if values.is_empty() {
                return;
            }
            let not_numbers: HashMap<_, _> = known
                .iter()
                .filter(|s| s.kind == "number" && values.get(&s.key).is_some_and(Value::is_string))
                .map(|s| (s.key.clone(), "invalid".to_string()))
                .collect();
            if !not_numbers.is_empty() {
                errors.set(not_numbers);
                return;
            }
            busy.set(true);
            errors.set(HashMap::new());
            let (settings, changes, errors, busy, round) = (settings.clone(), changes.clone(), errors.clone(), busy.clone(), round.clone());
            let (i18n, name) = (i18n.clone(), name.clone());
            spawn_local(async move {
                match call_save_plugin_settings(&server, &key, id, &values).await {
                    Ok(saved) => {
                        settings.set(Some(Ok(saved)));
                        changes.set(Changes::new());
                        round.set(*round + 1);
                        toast_success(&Dispatch::global(), format!("{name}: {}", i18n.t("plugins.settings_saved")));
                        load_interfaces(true);
                    }
                    Err(SettingsRefused::Fields(fields)) => errors.set(fields),
                    Err(SettingsRefused::Other(why)) => toast_error(&Dispatch::global(), format!("{} {why}", i18n.t("plugins.settings_not_saved"))),
                }
                busy.set(false);
            });
        })
    };

    let dirty = !changes.is_empty();
    let actions: Vec<_> = plugin.actions_for("settings").collect();
    let action_button = |action: &crate::requests::plugin_req::PluginAction| {
        let is_running = running.contains(&action.id);
        let requested = Requested { plugin_id: plugin.id, plugin: plugin.name.clone(), action: action.clone(), target: ActionTarget::Settings };
        let i18n = i18n.clone();
        let onclick = Callback::from(move |_: MouseEvent| request_action(&i18n, requested.clone()));
        html! {
            <button type="button" class="pm-btn pm-btn--sm plugin-action" key={action.id.clone()} title={action.label.clone()} {onclick} disabled={dirty || is_running}>
                if is_running { <span class="pm-spinner"></span> } else { <i class={classes!("ph", icon_class(action.icon.as_deref()))}></i> }
                <span>{ &action.label }</span>
            </button>
        }
    };
    let close = props.on_close.reform(|_: MouseEvent| ());
    let footer = html! {
        <>
            <button type="button" class="pm-btn pm-btn--ghost" onclick={close}>{ i18n.t(if dirty { "common.cancel" } else { "common.close" }) }</button>
            if plugin.has_settings {
                <button type="submit" form="plugin-settings" class="pm-btn pm-btn--primary" disabled={!dirty || *busy}>
                    if *busy { <span class="pm-spinner"></span> }
                    { i18n.t("plugins.save") }
                </button>
            }
        </>
    };
    html! {
        <Modal title={plugin.name.clone()} subtitle={plugin.description.clone().map(AttrValue::from)}
            icon={Some(AttrValue::Static("ph-plugs-connected"))} on_close={props.on_close.clone()} dismissible={!*busy} footer={Some(footer)}>
            <div class="plugin-state">
                { connection_chip(&i18n, plugin) }
                { status_line(plugin) }
            </div>
            if !actions.is_empty() {
                <div class="pm-stack pm-stack--tight">
                    <div class="pm-inline">{ for actions.into_iter().map(action_button) }</div>
                    if dirty { <span class="pm-hint">{ i18n.t("plugins.save_first") }</span> }
                </div>
            }
            if plugin.has_settings {
                <div class="pm-callout">
                    <i class="ph ph-info"></i>
                    <span>
                        { i18n.t("plugins.goes_to").replace("{name}", &plugin.name) }
                        if !plugin.connected { { " " }{ i18n.t("plugins.goes_later") } }
                    </span>
                </div>
                {
                    match &*settings {
                        None => html! { <div class="pm-hint"><i class="ph ph-spinner animate-spin"></i></div> },
                        Some(Err(why)) => html! { <p class="pm-error" role="alert"><i class="ph ph-warning-circle"></i>{ format!("{} {why}", i18n.t("plugins.settings_not_loaded")) }</p> },
                        Some(Ok(list)) => html! {
                            <form ref={form} id="plugin-settings" key={*round} class="plugin-form" novalidate={true} {onsubmit}>
                                { for list.iter().map(|s| html! {
                                    <Field key={s.key.clone()} setting={s.clone()} changed={changes.get(&s.key).cloned()}
                                        error={errors.get(&s.key).map(|code| refusal(&i18n, code, Some(s)))} on_change={on_change.clone()} />
                                }) }
                                if errors.keys().any(|k| !list.iter().any(|s| &s.key == k)) {
                                    <p class="pm-error" role="alert"><i class="ph ph-warning-circle"></i>{ i18n.t("plugins.settings_not_saved") }</p>
                                }
                            </form>
                        },
                    }
                }
            }
        </Modal>
    }
}
