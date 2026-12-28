// Admin: the private networks and host names the server may fetch feeds, audio and images from,
// with a checker that shows what the server does with a URL and offers what to trust.

use super::ui::{use_question, Question};
use crate::components::context::{AppState, NotificationState};
use crate::requests::setting_reqs::{
    call_add_trusted_network, call_check_trusted_url, call_get_trusted_networks, call_remove_trusted_network,
    AddressReport, CheckUrlResult, TrustedNetwork,
};
use crate::components::i18n::use_translation;
use wasm_bindgen_futures::spawn_local;
use web_sys::HtmlInputElement;
use yew::prelude::*;
use yewdux::prelude::*;

fn notify_error(message: String) {
    Dispatch::<NotificationState>::global().reduce_mut(|s| s.error_message = Some(message));
}

fn notify_info(message: String) {
    Dispatch::<NotificationState>::global().reduce_mut(|s| s.info_message = Some(message));
}

/// Translation key naming a kind of address space.
fn kind_key(kind: &str) -> &'static str {
    match kind {
        "public" => "trusted_networks.kind_public",
        "loopback" => "trusted_networks.kind_loopback",
        "private" => "trusted_networks.kind_private",
        "shared" => "trusted_networks.kind_shared",
        "benchmarking" => "trusted_networks.kind_benchmarking",
        "unique_local" => "trusted_networks.kind_unique_local",
        "link_local" => "trusted_networks.kind_link_local",
        "unspecified" => "trusted_networks.kind_unspecified",
        "multicast" => "trusted_networks.kind_multicast",
        "documentation" => "trusted_networks.kind_documentation",
        _ => "trusted_networks.kind_reserved",
    }
}

fn add_error_key(code: &str) -> &'static str {
    match code {
        "empty" => "trusted_networks.error_empty",
        "public" => "trusted_networks.error_public",
        "not_trustable" => "trusted_networks.error_not_trustable",
        "too_wide" => "trusted_networks.error_too_wide",
        "exists" => "trusted_networks.error_exists",
        _ => "trusted_networks.error_invalid",
    }
}

fn input_value(e: &InputEvent) -> String {
    e.target_unchecked_into::<HtmlInputElement>().value()
}

/// Group digits: 16777216 -> "16,777,216".
fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Ranges most self-hosters want, offered as one-click additions.
const PRESETS: &[(&str, &str)] = &[
    ("192.168.0.0/16", "trusted_networks.preset_home"),
    ("10.0.0.0/8", "trusted_networks.preset_ten"),
    ("172.16.0.0/12", "trusted_networks.preset_docker"),
    ("100.64.0.0/10", "trusted_networks.preset_tailscale"),
];

#[function_component(TrustedNetworksSection)]
pub fn trusted_networks_section() -> Html {
    let (i18n, _) = use_translation();
    let (state, _) = use_store::<AppState>();
    let auth = state
        .auth_details
        .as_ref()
        .and_then(|a| a.api_key.clone().map(|k| (a.server_name.clone(), k)));

    let entries = use_state(|| None::<Vec<TrustedNetwork>>);
    let reload = use_state(|| 0u32);
    let value = use_state(String::new);
    let label = use_state(String::new);
    let add_error = use_state(|| None::<String>);
    let adding = use_state(|| false);
    let removing = use_state(|| None::<i32>);
    let check_url = use_state(String::new);
    let checking = use_state(|| false);
    let check = use_state(|| None::<CheckUrlResult>);

    {
        let (entries, auth) = (entries.clone(), auth.clone());
        use_effect_with((auth.clone(), *reload), move |_| {
            if let Some((server, key)) = auth {
                spawn_local(async move {
                    match call_get_trusted_networks(&server, &key).await {
                        Ok(t) => entries.set(Some(t.entries)),
                        Err(e) => notify_error(e.to_string()),
                    }
                });
            }
            || ()
        });
    }

    // Re-runs the URL check (after the trust list changed), if one is shown.
    let run_check = {
        let (auth, check, checking) = (auth.clone(), check.clone(), checking.clone());
        Callback::from(move |target: String| {
            let Some((server, key)) = auth.clone() else { return };
            if target.trim().is_empty() {
                return;
            }
            let (check, checking) = (check.clone(), checking.clone());
            checking.set(true);
            spawn_local(async move {
                match call_check_trusted_url(&server, &key, target.trim()).await {
                    Ok(r) => check.set(Some(r)),
                    Err(e) => notify_error(e.to_string()),
                }
                checking.set(false);
            });
        })
    };

    // Adds an entry; `from_form` clears the form on success.
    let add = {
        let (auth, reload, add_error, adding) = (auth.clone(), reload.clone(), add_error.clone(), adding.clone());
        let (value, label, check_url, run_check, check) = (value.clone(), label.clone(), check_url.clone(), run_check.clone(), check.clone());
        let added_msg = i18n.t("trusted_networks.added").to_string();
        let messages: Vec<(&'static str, String)> = ["empty", "invalid", "public", "not_trustable", "too_wide", "exists"]
            .into_iter()
            .map(|c| (c, i18n.t(add_error_key(c)).to_string()))
            .collect();
        Callback::from(move |(raw, entry_label, from_form): (String, Option<String>, bool)| {
            let Some((server, key)) = auth.clone() else { return };
            let (reload, add_error, adding, value, label) = (reload.clone(), add_error.clone(), adding.clone(), value.clone(), label.clone());
            let (check_url, run_check, check, added_msg) = ((*check_url).clone(), run_check.clone(), check.clone(), added_msg.clone());
            let messages = messages.clone();
            adding.set(true);
            add_error.set(None);
            spawn_local(async move {
                match call_add_trusted_network(&server, &key, &raw, entry_label.as_deref()).await {
                    Ok(r) => match (r.entry, r.error) {
                        (Some(entry), _) => {
                            if from_form {
                                value.set(String::new());
                                label.set(String::new());
                            }
                            notify_info(added_msg.replace("{value}", &entry.value));
                            reload.set(*reload + 1);
                            if check.is_some() {
                                run_check.emit(check_url);
                            }
                        }
                        (None, Some(code)) => {
                            if from_form {
                                add_error.set(Some(code));
                            } else {
                                let msg = messages.iter().find(|(c, _)| *c == code).map(|(_, m)| m.clone()).unwrap_or(code);
                                notify_error(msg);
                            }
                        }
                        (None, None) => {}
                    },
                    Err(e) => notify_error(e.to_string()),
                }
                adding.set(false);
            });
        })
    };

    let (ask, question_dialog) = use_question();
    let remove = {
        let (auth, reload, removing, check, check_url, run_check) =
            (auth.clone(), reload.clone(), removing.clone(), check.clone(), check_url.clone(), run_check.clone());
        let (question, action) = (i18n.t("trusted_networks.remove_confirm"), i18n.t("trusted_networks.remove"));
        Callback::from(move |entry: TrustedNetwork| {
            let Some((server, key)) = auth.clone() else { return };
            let (reload, removing, check, check_url, run_check) =
                (reload.clone(), removing.clone(), check.clone(), (*check_url).clone(), run_check.clone());
            let message = question.replace("{value}", &entry.value);
            let run = Callback::from(move |_: ()| {
                let (server, key, id) = (server.clone(), key.clone(), entry.id);
                let (reload, removing, check, check_url, run_check) =
                    (reload.clone(), removing.clone(), check.clone(), check_url.clone(), run_check.clone());
                removing.set(Some(id));
                spawn_local(async move {
                    if let Err(e) = call_remove_trusted_network(&server, &key, id).await {
                        notify_error(e.to_string());
                    }
                    removing.set(None);
                    reload.set(*reload + 1);
                    if check.is_some() {
                        run_check.emit(check_url);
                    }
                });
            });
            ask.emit(Question { message, action: action.clone(), run });
        })
    };

    let on_value = {
        let (value, add_error) = (value.clone(), add_error.clone());
        Callback::from(move |e: InputEvent| {
            value.set(input_value(&e));
            add_error.set(None);
        })
    };
    let on_label = {
        let label = label.clone();
        Callback::from(move |e: InputEvent| label.set(input_value(&e)))
    };
    let on_add_submit = {
        let (add, value, label) = (add.clone(), value.clone(), label.clone());
        Callback::from(move |e: SubmitEvent| {
            e.prevent_default();
            let l = (*label).trim().to_string();
            add.emit(((*value).clone(), (!l.is_empty()).then_some(l), true));
        })
    };
    let on_check_input = {
        let check_url = check_url.clone();
        Callback::from(move |e: InputEvent| check_url.set(input_value(&e)))
    };
    let on_check_submit = {
        let (run_check, check_url) = (run_check.clone(), check_url.clone());
        Callback::from(move |e: SubmitEvent| {
            e.prevent_default();
            run_check.emit((*check_url).clone());
        })
    };

    let Some(list) = (*entries).clone() else {
        return html! { <div class="settings-row"><div class="settings-row-desc"><i class="ph ph-spinner animate-spin"></i></div></div> };
    };

    // --- URL checker -------------------------------------------------------------------------
    let address_row = |a: &AddressReport| -> Html {
        let (icon, chip_class, verdict) = match a.verdict.as_str() {
            "public" => ("ph-globe-simple", "tn-chip tn-chip-ok", i18n.t("trusted_networks.verdict_public").to_string()),
            "trusted" => (
                "ph-shield-check",
                "tn-chip tn-chip-ok",
                match &a.trusted_by {
                    Some(by) => i18n.t("trusted_networks.verdict_trusted_by").replace("{value}", by),
                    None => i18n.t("trusted_networks.verdict_trusted").to_string(),
                },
            ),
            "blocked" => ("ph-prohibit", "tn-chip tn-chip-warn", i18n.t("trusted_networks.verdict_blocked").to_string()),
            _ => ("ph-lock", "tn-chip tn-chip-bad", i18n.t("trusted_networks.verdict_never").to_string()),
        };
        let kind = match &a.block {
            Some(block) => format!("{} · {}", i18n.t(kind_key(&a.kind)), block),
            None => i18n.t(kind_key(&a.kind)).to_string(),
        };
        html! {
            <div class="tn-address">
                <i class={classes!("ph", icon)}></i>
                <code class="tn-mono">{ &a.ip }</code>
                <span class="tn-address-kind">{ kind }</span>
                <span class={chip_class}>{ verdict }</span>
            </div>
        }
    };

    let check_result = match &*check {
        None => html! {},
        Some(r) => {
            let host = r.report.host.clone().unwrap_or_default();
            let headline = if let Some(err) = &r.report.error {
                html! {
                    <div class="tn-verdict tn-verdict-bad">
                        <i class="ph ph-warning-circle"></i>
                        <div>
                            <div>{ i18n.t("trusted_networks.check_failed") }</div>
                            <div class="settings-row-desc">{ err }</div>
                        </div>
                    </div>
                }
            } else if r.report.allowed {
                let private = r.report.addresses.iter().any(|a| a.verdict == "trusted");
                let text = if private { "trusted_networks.check_allowed_trusted" } else { "trusted_networks.check_allowed_public" };
                html! {
                    <div class="tn-verdict tn-verdict-ok">
                        <i class="ph ph-check-circle"></i>
                        <div>{ i18n.t(text).replace("{host}", &host) }</div>
                    </div>
                }
            } else {
                let never = r.report.addresses.iter().any(|a| a.verdict == "never");
                html! {
                    <div class="tn-verdict tn-verdict-bad">
                        <i class="ph ph-prohibit"></i>
                        <div>
                            <div>{ i18n.t("trusted_networks.check_refused").replace("{host}", &host) }</div>
                            if never {
                                <div class="settings-row-desc">{ i18n.t("trusted_networks.check_never_hint") }</div>
                            }
                        </div>
                    </div>
                }
            };
            let suggestions = r.suggestions.iter().map(|s| {
                let text = match s.kind.as_str() {
                    "host" => i18n.t("trusted_networks.suggest_host"),
                    "address" => i18n.t("trusted_networks.suggest_address"),
                    _ => i18n.t("trusted_networks.suggest_block"),
                }
                .replace("{value}", &s.value);
                let (add, v) = (add.clone(), s.value.clone());
                let onclick = Callback::from(move |_: MouseEvent| add.emit((v.clone(), None, false)));
                let primary = s.kind != "block";
                html! {
                    <button class={classes!("btn", if primary { "btn-primary" } else { "btn-ghost" })} disabled={*adding} {onclick}>
                        <i class="ph ph-shield-plus"></i>{ text }
                    </button>
                }
            });
            html! {
                <div class="tn-check-result">
                    { headline }
                    if !r.report.addresses.is_empty() {
                        <div class="tn-addresses">{ for r.report.addresses.iter().map(address_row) }</div>
                    }
                    if !r.suggestions.is_empty() {
                        <div class="tn-suggestions">
                            <div class="settings-row-desc">{ i18n.t("trusted_networks.suggest_intro") }</div>
                            <div class="tn-suggestion-buttons">{ for suggestions }</div>
                        </div>
                    }
                </div>
            }
        }
    };

    // --- Trusted entries ---------------------------------------------------------------------
    let entry_row = |t: &TrustedNetwork| -> Html {
        let busy = *removing == Some(t.id);
        let (icon, desc) = match t.kind.as_str() {
            "network" => {
                let kind = t.address_kind.as_deref().map(|k| i18n.t(kind_key(k)).to_string()).unwrap_or_default();
                let size = match (t.address_count, t.prefix_len, t.max_prefix_len) {
                    (Some(1), _, _) => i18n.t("trusted_networks.one_address").to_string(),
                    (Some(n), _, _) => i18n.t("trusted_networks.n_addresses").replace("{count}", &group(n)),
                    (None, Some(p), Some(m)) => i18n.t("trusted_networks.n_addresses").replace("{count}", &format!("2^{}", m - p)),
                    _ => String::new(),
                };
                let range = match (&t.first, &t.last) {
                    (Some(f), Some(l)) if f != l => format!("{f} – {l}"),
                    (Some(f), _) => f.clone(),
                    _ => String::new(),
                };
                ("ph-network", [kind, range, size].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · "))
            }
            "host_suffix" => ("ph-tree-structure", i18n.t("trusted_networks.desc_suffix").replace("{value}", t.value.trim_start_matches("*."))),
            _ => ("ph-hard-drives", i18n.t("trusted_networks.desc_host").replace("{value}", &t.value)),
        };
        let loopback = t.address_kind.as_deref() == Some("loopback");
        let host_entry = t.kind != "network";
        let onclick = {
            let (remove, t) = (remove.clone(), t.clone());
            Callback::from(move |_: MouseEvent| remove.emit(t.clone()))
        };
        html! {
            <div class="settings-row">
                <div class="tn-entry">
                    <i class={classes!("ph", icon, "tn-entry-icon")}></i>
                    <div style="min-width:0">
                        <div class="settings-row-label">
                            <code class="tn-mono">{ &t.value }</code>
                            if let Some(l) = &t.label {
                                <span class="tn-entry-label">{ l }</span>
                            }
                        </div>
                        <div class="settings-row-desc">{ desc }</div>
                        if loopback {
                            <div class="settings-row-desc tn-caution"><i class="ph ph-warning"></i>{ i18n.t("trusted_networks.caution_loopback") }</div>
                        }
                        if host_entry {
                            <div class="settings-row-desc tn-caution"><i class="ph ph-info"></i>{ i18n.t("trusted_networks.caution_host") }</div>
                        }
                    </div>
                </div>
                <div class="settings-row-control">
                    <button class="btn btn-ghost" disabled={busy} {onclick}>
                        <i class={classes!("ph", if busy { "ph-spinner animate-spin" } else { "ph-trash" })}></i>{ i18n.t("trusted_networks.remove") }
                    </button>
                </div>
            </div>
        }
    };

    let presets = PRESETS.iter().filter(|(v, _)| !list.iter().any(|t| t.value == *v)).map(|(v, key)| {
        let (add, value, name) = (add.clone(), v.to_string(), i18n.t(key).to_string());
        let onclick = {
            let (value, name) = (value.clone(), name.clone());
            Callback::from(move |_: MouseEvent| add.emit((value.clone(), Some(name.clone()), false)))
        };
        html! {
            <button type="button" class="tn-preset" disabled={*adding} {onclick}>
                <i class="ph ph-plus"></i>
                <span>{ name }</span>
                <code class="tn-mono">{ value }</code>
            </button>
        }
    });
    let any_presets = PRESETS.iter().any(|(v, _)| !list.iter().any(|t| t.value == *v));

    html! {
        <>
            { question_dialog }
            <div class="settings-row">
                <div class="settings-row-desc tn-intro">{ i18n.t("trusted_networks.intro") }</div>
            </div>

            <div class="settings-subsection-title">{ i18n.t("trusted_networks.check_title") }</div>
            <div class="tn-block">
                <div class="settings-row-desc">{ i18n.t("trusted_networks.check_desc") }</div>
                <form class="tn-form" onsubmit={on_check_submit}>
                    <input type="text" class="input tn-grow" placeholder={i18n.t("trusted_networks.check_placeholder").to_string()}
                        value={(*check_url).clone()} oninput={on_check_input} spellcheck="false" autocapitalize="off" />
                    <button type="submit" class="btn btn-secondary" disabled={*checking || check_url.trim().is_empty()}>
                        <i class={classes!("ph", if *checking { "ph-spinner animate-spin" } else { "ph-magnifying-glass" })}></i>{ i18n.t("trusted_networks.check") }
                    </button>
                </form>
                { check_result }
            </div>

            <div class="settings-subsection-title">{ i18n.t("trusted_networks.list_title") }</div>
            if list.is_empty() {
                <div class="settings-row">
                    <div class="settings-row-desc">{ i18n.t("trusted_networks.none") }</div>
                </div>
            } else {
                { for list.iter().map(entry_row) }
            }

            <div class="settings-subsection-title">{ i18n.t("trusted_networks.add_title") }</div>
            <div class="tn-block">
                <form class="tn-form" onsubmit={on_add_submit}>
                    <input type="text" class="input tn-grow" placeholder={i18n.t("trusted_networks.add_placeholder").to_string()}
                        value={(*value).clone()} oninput={on_value} spellcheck="false" autocapitalize="off" />
                    <input type="text" class="input tn-label-input" placeholder={i18n.t("trusted_networks.label_placeholder").to_string()}
                        value={(*label).clone()} oninput={on_label} maxlength="255" />
                    <button type="submit" class="btn btn-primary" disabled={*adding || value.trim().is_empty()}>
                        <i class={classes!("ph", if *adding { "ph-spinner animate-spin" } else { "ph-plus" })}></i>{ i18n.t("trusted_networks.add") }
                    </button>
                </form>
                if let Some(code) = &*add_error {
                    <div class="tn-error"><i class="ph ph-warning-circle"></i>{ i18n.t(add_error_key(code)) }</div>
                }
                <div class="settings-row-desc">{ i18n.t("trusted_networks.add_help") }</div>
                if any_presets {
                    <div class="tn-presets">
                        <div class="settings-row-desc">{ i18n.t("trusted_networks.presets_intro") }</div>
                        <div class="tn-preset-list">{ for presets }</div>
                    </div>
                }
            </div>
        </>
    }
}
