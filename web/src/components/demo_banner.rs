//! On a public demo server: how long the visitor's throwaway account has left, and what the
//! demo turns off. Shows nothing for a normal account.

use gloo_timers::callback::Interval;
use yew::prelude::*;
use yew_router::prelude::use_navigator;
use yewdux::prelude::*;

use crate::components::context::AppState;
use crate::components::i18n::use_translation;
use crate::pages::routes::Route;
use crate::requests::demo_requests::call_get_demo_session;

fn now_secs() -> i64 {
    (js_sys::Date::now() / 1000.0) as i64
}

#[function_component(DemoBanner)]
pub fn demo_banner() -> Html {
    let (i18n, _) = use_translation();
    let navigator = use_navigator();
    let auth = use_selector(|s: &AppState| {
        s.auth_details.as_ref().and_then(|a| Some((a.server_name.clone(), a.api_key.clone()?)))
    });
    let expires_at = use_state(|| None::<i64>);
    // Redraws the countdown; the time itself is read on every render.
    let redraw = use_force_update();

    // Ask the server once per signed-in account.
    {
        let expires_at = expires_at.clone();
        use_effect_with((*auth).clone(), move |auth| {
            expires_at.set(None);
            if let Some((server_name, api_key)) = auth.clone() {
                wasm_bindgen_futures::spawn_local(async move {
                    if let Ok(Some(at)) = call_get_demo_session(&server_name, &api_key).await {
                        expires_at.set(Some(at));
                    }
                });
            }
            || ()
        });
    }

    // Count down while it shows.
    {
        let redraw = redraw.clone();
        use_effect_with(expires_at.is_some(), move |showing| {
            let interval = showing.then(|| Interval::new(30_000, move || redraw.force_update()));
            move || drop(interval)
        });
    }

    let Some(expires_at) = *expires_at else { return html! {} };
    let left = expires_at - now_secs();

    if left <= 0 {
        let restart = {
            let navigator = navigator.clone();
            Callback::from(move |_: MouseEvent| {
                if let Some(navigator) = &navigator {
                    navigator.push(&Route::LogOut);
                }
            })
        };
        return html! {
            <div class="demo-banner demo-banner--ended" role="status">
                <i class="ph ph-hourglass-simple-low" aria-hidden="true"></i>
                <span>{ i18n.t("demo.banner_ended") }</span>
                <button type="button" class="demo-banner-action" onclick={restart}>
                    { i18n.t("demo.banner_restart") }
                </button>
            </div>
        };
    }

    let minutes = (left + 59) / 60;
    let time = if minutes >= 60 {
        i18n.t("demo.hours_left")
            .replace("{hours}", &(minutes / 60).to_string())
            .replace("{minutes}", &(minutes % 60).to_string())
    } else {
        i18n.t("demo.minutes_left").replace("{minutes}", &minutes.to_string())
    };

    html! {
        <div class="demo-banner" role="status">
            <i class="ph ph-flask" aria-hidden="true"></i>
            <span class="demo-banner-time">{ i18n.t("demo.banner_active").replace("{time}", &time) }</span>
            <span class="demo-banner-limits">{ i18n.t("demo.banner_limits") }</span>
        </div>
    }
}
