//! Settings: yt-dlp, for admins (#793). YouTube breaks whenever Google changes its internals, and the
//! fix is always a newer yt-dlp, so the bundled one updates itself: daily, at startup, and from here.

use super::ui::{loading, row, say, say_failed, segments, switch_row, use_account};
use crate::components::context::NotificationState;
use crate::components::i18n::use_translation;
use crate::requests::notify::toast_error;
use crate::requests::pod_req::{
    call_get_ytdlp_settings, call_trigger_ytdlp_update, call_update_ytdlp_settings, YtDlpSettingsUpdate,
};
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;
use yewdux::prelude::*;

#[derive(Clone, PartialEq)]
struct Current {
    auto_update: bool,
    /// "stable" or "nightly"; nightly has YouTube fixes the same day.
    channel: String,
    version: Option<String>,
    last_updated: Option<String>,
    last_result: Option<String>,
}

#[function_component(YtDlpSettings)]
pub fn ytdlp_settings() -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    // Only admins can load it.
    let current = use_state(|| None::<Current>);
    let updating = use_state(|| false);
    let reload = use_state(|| 0u32);

    {
        let current = current.clone();
        use_effect_with((account.clone(), *reload), move |(account, _)| {
            if let Some((server, key, _)) = account.clone() {
                spawn_local(async move {
                    if let Ok(found) = call_get_ytdlp_settings(&server, &Some(key)).await {
                        let s = found.settings;
                        current.set(Some(Current {
                            auto_update: s.auto_update,
                            channel: if s.channel.is_empty() { "stable".to_string() } else { s.channel },
                            version: found.version,
                            last_updated: s.last_updated,
                            last_result: s.last_result,
                        }));
                    }
                });
            }
        });
    }
    let Some(now) = (*current).clone() else { return loading() };

    let save = {
        let (account, current, before) = (account.clone(), current.clone(), now.clone());
        let failed = i18n.t("ytdlp_settings.save_error");
        Callback::from(move |wanted: Current| {
            let Some((server, key, _)) = account.clone() else { return };
            let (current, before, failed) = (current.clone(), before.clone(), failed.clone());
            let update = YtDlpSettingsUpdate { auto_update: wanted.auto_update, channel: wanted.channel.clone() };
            current.set(Some(wanted));
            spawn_local(async move {
                if let Err(e) = call_update_ytdlp_settings(&server, &Some(key), &update).await {
                    current.set(Some(before));
                    say_failed(&failed, e);
                }
            });
        })
    };
    let on_auto = {
        let now = now.clone();
        save.reform(move |auto_update: bool| Current { auto_update, ..now.clone() })
    };
    let on_channel = {
        let now = now.clone();
        save.reform(move |channel: String| Current { channel, ..now.clone() })
    };
    let on_update = {
        let (updating, reload, failed) = (updating.clone(), reload.clone(), i18n.t("ytdlp_settings.update_error"));
        Callback::from(move |_: MouseEvent| {
            let Some((server, key, _)) = account.clone() else { return };
            let (updating, reload, failed) = (updating.clone(), reload.clone(), failed.clone());
            updating.set(true);
            spawn_local(async move {
                match call_trigger_ytdlp_update(&server, &Some(key)).await {
                    Ok(result) if result.success => say(result.detail),
                    Ok(result) => toast_error(&Dispatch::<NotificationState>::global(), result.detail),
                    Err(e) => say_failed(&failed, e),
                }
                updating.set(false);
                reload.set(*reload + 1);
            });
        })
    };

    let last = now.last_updated.as_ref().map(|when| {
        let result = now.last_result.as_ref().filter(|r| !r.is_empty()).map(|r| format!(" · {r}")).unwrap_or_default();
        format!("{}: {when}{result}", i18n.t("ytdlp_settings.last_update"))
    });
    let version = now.version.clone().unwrap_or_else(|| i18n.t("ytdlp_settings.version_unknown"));
    html! {
        <>
            { row(format!("yt-dlp {version}"), Some(last.unwrap_or_else(|| i18n.t("ytdlp_settings.intro"))), html! {
                <button type="button" class="pm-btn pm-btn--sm" onclick={on_update} disabled={*updating}>
                    if *updating { <span class="pm-spinner"></span> } else { <i class="ph ph-arrows-clockwise"></i> }
                    { i18n.t(if *updating { "ytdlp_settings.updating" } else { "ytdlp_settings.update_now" }) }
                </button>
            }) }
            { switch_row(i18n.t("ytdlp_settings.auto_update"), Some(i18n.t("ytdlp_settings.auto_update_desc")), now.auto_update, false, on_auto) }
            { row(i18n.t("ytdlp_settings.channel"), Some(i18n.t("ytdlp_settings.channel_desc")),
                segments(&i18n.t("ytdlp_settings.channel"),
                    &[("stable", i18n.t("ytdlp_settings.channel_stable")), ("nightly", i18n.t("ytdlp_settings.channel_nightly"))],
                    &now.channel, on_channel)) }
        </>
    }
}
