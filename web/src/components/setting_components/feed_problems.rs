// Feed problems: the user's podcasts whose refresh keeps failing, and podcasts a sync app
// subscribed to that couldn't be added, with what can be done about each.

use super::ui::{cover, empty, heading, icon_button, item, lead_icon, loading, use_account};
use crate::components::context::{AppState, NotificationState};
use crate::components::modal::ConfirmModal;
use crate::requests::pod_req::{call_remove_podcasts, call_set_auto_refresh, RemovePodcastValues};
use crate::requests::setting_reqs::{
    call_dismiss_import, call_get_feed_problems, call_refresh_failing_feed, call_remove_import,
    call_retry_import, FailingFeed, FeedProblems, ImportFailure,
};
use crate::components::i18n::use_translation;
use wasm_bindgen::JsValue;
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;
use yewdux::prelude::*;

fn notify_error(message: String) {
    Dispatch::<NotificationState>::global().reduce_mut(|s| s.error_message = Some(message));
}

fn notify_info(message: String) {
    Dispatch::<NotificationState>::global().reduce_mut(|s| s.info_message = Some(message));
}

fn fmt_time(secs: i64) -> String {
    js_sys::Date::new(&JsValue::from_f64(secs as f64 * 1000.0))
        .to_locale_string("default", &JsValue::UNDEFINED)
        .as_string()
        .unwrap_or_default()
}

/// The translation key describing an error kind from the API.
pub fn kind_key(kind: &str) -> &'static str {
    match kind {
        "gone" => "feed_problems.kind_gone",
        "auth" => "feed_problems.kind_auth",
        "not_feed" => "feed_problems.kind_not_feed",
        "unreachable" => "feed_problems.kind_unreachable",
        "server" => "feed_problems.kind_server",
        "throttled" => "feed_problems.kind_throttled",
        "blocked" => "feed_problems.kind_blocked",
        _ => "feed_problems.kind_other",
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Refresh(i32),
    Pause(i32),
    Unsubscribe(i32),
    Retry(i32),
    Remove(i32),
    Dismiss(i32),
}

impl Action {
    /// The row it's for, to show it as busy.
    fn row(self) -> String {
        match self {
            Action::Refresh(id) | Action::Pause(id) | Action::Unsubscribe(id) => format!("feed-{id}"),
            Action::Retry(id) | Action::Remove(id) | Action::Dismiss(id) => format!("import-{id}"),
        }
    }
}

#[function_component(FeedProblemsSection)]
pub fn feed_problems_section() -> Html {
    let (i18n, _) = use_translation();
    let account = use_account();
    let problems = use_state(|| None::<FeedProblems>);
    let busy = use_state(|| None::<String>);
    // What to ask before doing, and the question.
    let asking = use_state(|| None::<(Action, String)>);
    let reload = use_state(|| 0u32);

    {
        let problems = problems.clone();
        use_effect_with((account.clone(), *reload), move |(account, _)| {
            if let Some((server, key, _)) = account.clone() {
                spawn_local(async move {
                    match call_get_feed_problems(&server, &key).await {
                        Ok(p) => problems.set(Some(p)),
                        Err(e) => notify_error(e.to_string()),
                    }
                });
            }
        });
    }

    // Runs an action for one row, then reloads the list.
    let run = {
        let (account, busy, asking, reload) = (account.clone(), busy.clone(), asking.clone(), reload.clone());
        Callback::from(move |(action, done): (Action, Option<String>)| {
            let Some((server, key, user_id)) = account.clone() else { return };
            let (busy, reload) = (busy.clone(), reload.clone());
            asking.set(None);
            busy.set(Some(action.row()));
            spawn_local(async move {
                let result = match action {
                    Action::Refresh(id) => call_refresh_failing_feed(&server, &key, id).await.map(|_| ()),
                    Action::Pause(id) => call_set_auto_refresh(&server, &key, id, false).await,
                    Action::Unsubscribe(podcast_id) => {
                        let values = RemovePodcastValues { podcast_id, user_id, is_youtube: false };
                        call_remove_podcasts(&server, &Some(key), &values).await.map(|_| ())
                    }
                    Action::Retry(id) => call_retry_import(&server, &key, id).await.map(|_| ()),
                    Action::Remove(id) => call_remove_import(&server, &key, id).await.map(|_| ()),
                    Action::Dismiss(id) => call_dismiss_import(&server, &key, id).await.map(|_| ()),
                };
                match result {
                    Ok(()) => {
                        if let Some(done) = done {
                            notify_info(done);
                        }
                    }
                    Err(e) => notify_error(e.to_string()),
                }
                busy.set(None);
                reload.set(*reload + 1);
            });
        })
    };

    let Some(p) = (*problems).clone() else { return loading() };
    if p.feeds.is_empty() && p.imports.is_empty() {
        return empty("ph-check-circle", i18n.t("feed_problems.none"));
    }

    let ask = |action: Action, question: String| {
        let asking = asking.clone();
        Callback::from(move |_: MouseEvent| asking.set(Some((action, question.clone()))))
    };
    let feed_entry = |f: &FailingFeed| -> Html {
        let working = busy.as_deref() == Some(Action::Refresh(f.podcast_id).row().as_str());
        let id = f.podcast_id;
        let paused = i18n.t("feed_problems.stopped_refreshing").replace("{name}", &f.name);
        let question = i18n.t("feed_problems.unsubscribe_confirm").replace("{name}", &f.name);
        let since = f.failing_since.map(fmt_time).unwrap_or_default();
        item(
            cover(f.artwork.as_deref()),
            html! { { &f.name } },
            html! {
                <>
                    <div>{ i18n.t(kind_key(&f.kind)) }</div>
                    <div>{ i18n.t("feed_problems.failing_since").replace("{time}", &since).replace("{count}", &f.failures.to_string()) }</div>
                    if let Some(error) = &f.error { <div class="st-mono">{ error }</div> }
                </>
            },
            html! {
                <>
                    { icon_button(if working { "ph-spinner animate-spin" } else { "ph-arrows-clockwise" }, i18n.t("feed_problems.refresh_now"),
                        working, run.reform(move |_: MouseEvent| (Action::Refresh(id), None))) }
                    { icon_button("ph-pause", i18n.t("feed_problems.stop_refreshing"), working,
                        run.reform(move |_: MouseEvent| (Action::Pause(id), Some(paused.clone())))) }
                    { icon_button("ph-trash", i18n.t("feed_problems.unsubscribe"), working, ask(Action::Unsubscribe(id), question)) }
                </>
            },
        )
    };
    let import_entry = |f: &ImportFailure| -> Html {
        let working = busy.as_deref() == Some(Action::Retry(f.id).row().as_str());
        let id = f.id;
        let done = i18n.t("feed_problems.retry_started");
        let source = i18n.t(if f.source == "target" { "feed_problems.from_external" } else { "feed_problems.from_app" });
        let next = match f.next_attempt_at {
            Some(t) => i18n.t("feed_problems.next_retry").replace("{time}", &fmt_time(t)),
            None => i18n.t("feed_problems.gave_up"),
        };
        item(
            lead_icon("ph-rss"),
            html! { <span class="st-any-break">{ &f.feed_url }</span> },
            html! {
                <>
                    <div>{ format!("{source} · {}", i18n.t(kind_key(&f.kind))) }</div>
                    <div>{ next }</div>
                </>
            },
            html! {
                <>
                    { icon_button(if working { "ph-spinner animate-spin" } else { "ph-arrows-clockwise" }, i18n.t("feed_problems.retry"),
                        working, run.reform(move |_: MouseEvent| (Action::Retry(id), Some(done.clone())))) }
                    { icon_button("ph-x", i18n.t("feed_problems.dismiss"), working, run.reform(move |_: MouseEvent| (Action::Dismiss(id), None))) }
                    { icon_button("ph-trash", i18n.t("feed_problems.unsubscribe"), working,
                        ask(Action::Remove(id), i18n.t("feed_problems.remove_import_confirm"))) }
                </>
            },
        )
    };

    html! {
        <>
            if let Some((action, question)) = (*asking).clone() {
                <ConfirmModal title={i18n.t("feed_problems.unsubscribe")} message={Some(AttrValue::from(question))}
                    confirm_label={i18n.t("feed_problems.unsubscribe")} cancel_label={Some(AttrValue::from(i18n.t("common.cancel")))}
                    icon={Some(AttrValue::Static("ph-trash"))} danger=true
                    on_confirm={run.reform(move |_| (action, None))}
                    on_close={let asking = asking.clone(); Callback::from(move |_: ()| asking.set(None))} />
            }
            if !p.feeds.is_empty() {
                { heading(i18n.t("feed_problems.feeds_title"), Some(i18n.t("feed_problems.stop_refreshing_hint")), html! {}) }
                <div class="st-list">{ for p.feeds.iter().map(feed_entry) }</div>
            }
            if !p.imports.is_empty() {
                { heading(i18n.t("feed_problems.imports_title"), Some(i18n.t("feed_problems.imports_desc")), html! {}) }
                <div class="st-list">{ for p.imports.iter().map(import_entry) }</div>
            }
        </>
    }
}

#[derive(Properties, PartialEq)]
pub struct FeedProblemBannerProps {
    pub podcast_id: i32,
}

/// Shown on a podcast's page while its feed keeps failing, linking to the feed problems list.
#[function_component(FeedProblemBanner)]
pub fn feed_problem_banner(props: &FeedProblemBannerProps) -> Html {
    let (i18n, _) = use_translation();
    let (state, _) = use_store::<AppState>();
    let auth = state
        .auth_details
        .as_ref()
        .and_then(|a| a.api_key.clone().map(|k| (a.server_name.clone(), k)));
    let failing = use_state(|| None::<FailingFeed>);
    {
        let failing = failing.clone();
        let podcast_id = props.podcast_id;
        use_effect_with((auth, podcast_id), move |(auth, podcast_id)| {
            failing.set(None);
            if let (Some((server, key)), id) = (auth.clone(), *podcast_id) {
                if id > 0 {
                    spawn_local(async move {
                        if let Ok(p) = call_get_feed_problems(&server, &key).await {
                            failing.set(p.feeds.into_iter().find(|f| f.podcast_id == id && f.reported));
                        }
                    });
                }
            }
            || ()
        });
    }
    let Some(f) = (*failing).clone() else { return html! {} };
    let open = Callback::from(|_: MouseEvent| {
        yew_router::history::History::push(&yew_router::history::BrowserHistory::new(), "/settings?section=feed_problems");
    });
    html! {
        <div class="sync-notice" role="status">
            <i class="ph ph-warning-circle"></i>
            <div class="sync-notice-text">
                <div>{ i18n.t("feed_problems.banner") }</div>
                <div style="opacity:.8">{ i18n.t(kind_key(&f.kind)) }</div>
            </div>
            <button class="btn btn-secondary" onclick={open}>{ i18n.t("feed_problems.open") }</button>
        </div>
    }
}
