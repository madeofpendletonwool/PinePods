//! "Where was I?": after a break, going on with an episode offers a recap of what was heard so
//! far. The card floats above the player, never holds up playing, and comes once per start.
//! None of it exists while the server has no language model, or no transcript for the episode.

use wasm_bindgen_futures::spawn_local;
use web_sys::{HtmlSelectElement, MouseEvent};
use yew::prelude::*;
use yewdux::prelude::*;

use crate::components::ask::{error_text, failure_text, progress, use_ask_ready, use_poll, AskState, RemoteNotice};
use crate::components::context::{NotificationState, UIState};
use crate::components::gen_funcs::format_time_rm_hour;
use crate::components::i18n::use_translation;
use crate::requests::ask_req::{self, AskError, Recap, RecapSettings as Settings};
use crate::requests::notify::{toast_error, toast_info};

#[derive(Clone, Debug, PartialEq)]
pub struct Offered {
    pub episode_id: i32,
    /// Where the episode was left, in seconds.
    pub position: i32,
    pub days: i64,
    /// Once asked for.
    pub recap: Option<Recap>,
}

#[derive(Store, Clone, Default, PartialEq)]
pub struct RecapState {
    pub offered: Option<Offered>,
    /// Counts starts, so an answer about an earlier one is dropped.
    start: u32,
}

/// An episode is being started at `position`. `left_off` when that's where the user left it,
/// rather than a moment they picked.
pub fn started(episode_id: i32, is_youtube: bool, position: f64, left_off: bool) {
    let recaps = Dispatch::<RecapState>::global();
    recaps.reduce_mut(|s| {
        s.offered = None;
        s.start += 1;
    });
    // What this device played last and hasn't sent yet: the server can't know when that was.
    let unsent = || crate::components::progress::load().get(episode_id, is_youtube).is_some();
    if !left_off || is_youtube || episode_id == 0 || position < 1.0 || !Dispatch::<AskState>::global().get().ready || unsent() {
        return;
    }
    let (start, position) = (recaps.get().start, position as i32);
    spawn_local(async move {
        let Ok(offer) = ask_req::call_get_recap_offer(episode_id, position).await else { return };
        if !offer.offer || recaps.get().start != start {
            return;
        }
        recaps.reduce_mut(|s| s.offered = Some(Offered { episode_id, position, days: offer.days, recap: None }));
        if offer.mode == "auto" {
            // Not asked for, so it doesn't complain either.
            let made = ask_req::call_start_recap(episode_id, position).await;
            show(start, made.ok());
        }
    });
}

/// Show how far the recap is, unless the card was closed or another episode started.
fn show(start: u32, recap: Option<Recap>) {
    Dispatch::<RecapState>::global().reduce_mut(|s| {
        if s.start == start {
            if let Some(offered) = s.offered.as_mut() {
                offered.recap = recap;
            }
        }
    });
}

fn close() {
    Dispatch::<RecapState>::global().reduce_mut(|s| s.offered = None);
}

#[function_component(RecapCard)]
pub fn recap_card() -> Html {
    let (i18n, _) = use_translation();
    let ready = use_ask_ready();
    let state = use_store_value::<RecapState>();
    let playing = use_selector(|s: &UIState| s.currently_playing.as_ref().filter(|p| !p.is_youtube).map(|p| p.episode_id));
    let expanded = use_selector(|s: &UIState| s.is_expanded);
    let round = use_state(|| 0u32);
    let offered = state.offered.clone().filter(|o| ready && *playing == Some(o.episode_id));
    let running = offered.as_ref().and_then(|o| o.recap.as_ref()).is_some_and(|r| r.status == "running");
    let start = state.start;
    let place = offered.as_ref().map(|o| (o.episode_id, o.position));
    {
        let next = round.clone();
        let load = Callback::from(move |_: ()| {
            let Some((id, position)) = place else { return };
            let next = next.clone();
            spawn_local(async move {
                if let Ok(now) = ask_req::call_get_recap(id, position).await {
                    show(start, Some(now));
                }
                next.set(*next + 1);
            });
        });
        use_poll(running, load, *round);
    }
    let Some(offered) = offered else { return html! {} };

    let make = {
        let i18n = i18n.clone();
        let (id, position) = (offered.episode_id, offered.position);
        Callback::from(move |_: MouseEvent| {
            let i18n = i18n.clone();
            show(start, Some(Recap { status: "running".into(), ..Default::default() }));
            spawn_local(async move {
                match ask_req::call_start_recap(id, position).await {
                    Ok(now) => show(start, Some(now)),
                    Err(e) => {
                        show(start, None);
                        if e != AskError::Gone {
                            toast_error(&Dispatch::<NotificationState>::global(), error_text(&i18n, &e));
                        }
                    }
                }
            });
        })
    };
    let turn_off = {
        let i18n = i18n.clone();
        Callback::from(move |_: MouseEvent| {
            let i18n = i18n.clone();
            spawn_local(async move {
                let toasts = Dispatch::<NotificationState>::global();
                match ask_req::call_update_recap_settings(&serde_json::json!({ "mode": "off" })).await {
                    Ok(_) => {
                        close();
                        toast_info(&toasts, i18n.t("recap.turned_off"));
                    }
                    Err(e) => toast_error(&toasts, error_text(&i18n, &e)),
                }
            });
        })
    };
    let ago = if offered.days == 1 { i18n.t("recap.one_day") } else { i18n.t("recap.days").replace("{count}", &offered.days.to_string()) };
    let left_at = format_time_rm_hour(offered.position);
    let body = match offered.recap.as_ref().map(|r| (r.status.as_str(), r)) {
        Some(("running", r)) => progress(&i18n, r.stage.as_deref(), 0.0),
        Some(("ready", r)) => html! {
            <>
                if let Some(earlier) = &r.earlier { <p class="recap-text recap-earlier">{ earlier }</p> }
                <p class="recap-text"><strong>{ i18n.t("recap.recent") }{" "}</strong>{ r.recent.clone().unwrap_or_default() }</p>
                <ul class="ts-moments">
                    { for r.moments.iter().filter_map(|m| m.start.map(|t| (t, &m.text))).map(|(t, text)| html! {
                        <li class="ts-moment">
                            <button type="button" class="ts-moment-time" title={i18n.t("ask.play_from")}
                                onclick={Callback::from(move |_: MouseEvent| crate::components::player_ui::seek_to(t))}>
                                <i class="ph ph-play"></i>{ format_time_rm_hour(t as i32) }
                            </button>
                            <span class="ts-moment-text">{ text }</span>
                        </li>
                    }) }
                </ul>
                <div class="recap-tools">
                    <button type="button" class="ask-link" onclick={Callback::from({
                        let at = f64::from(offered.position);
                        move |_: MouseEvent| crate::components::player_ui::seek_to(at)
                    })}>{ i18n.t("recap.back").replace("{time}", &left_at) }</button>
                </div>
                <p class="ask-fine">{ i18n.t("recap.note").replace("{time}", &left_at) }</p>
            </>
        },
        other => html! {
            <>
                <p class="recap-text">
                    if let Some((_, r)) = other { { failure_text(&i18n, r.error.as_deref()) } } else { { format!("{ago} {}", i18n.t("recap.offer")) } }
                </p>
                <RemoteNotice text="recap.remote_notice" />
                <div class="recap-tools">
                    <button type="button" class="inbox-tool ask-tool" onclick={make}>
                        <i class="ph ph-clock-counter-clockwise"></i>
                        <span>{ i18n.t(if other.is_some() { "ask.try_again" } else { "recap.make" }) }</span>
                    </button>
                </div>
            </>
        },
    };
    html! {
        <section class={classes!("recap-card", expanded.then_some("is-over"))} aria-label={i18n.t("recap.title")}>
            <header>
                <h3><i class="ph ph-clock-counter-clockwise"></i>{ i18n.t("recap.title") }</h3>
                <button type="button" class="ln-icon-btn" aria-label={i18n.t("recap.dismiss")} title={i18n.t("recap.dismiss")}
                    onclick={Callback::from(|_: MouseEvent| close())}><i class="ph ph-x"></i></button>
            </header>
            <div class="recap-body">{ body }</div>
            <button type="button" class="ask-link recap-off" onclick={turn_off}>{ i18n.t("recap.turn_off") }</button>
        </section>
    }
}

/// Whether and when recaps are offered. Nothing while there's no language model to make them.
#[function_component(RecapSettings)]
pub fn recap_settings() -> Html {
    let (i18n, _) = use_translation();
    let ready = use_ask_ready();
    let settings = use_state(|| None::<Settings>);
    {
        let settings = settings.clone();
        use_effect_with(ready, move |ready| {
            if *ready {
                spawn_local(async move {
                    if let Ok(s) = ask_req::call_get_recap_settings().await {
                        settings.set(Some(s));
                    }
                });
            }
        });
    }
    let Some(current) = (*settings).clone().filter(|_| ready) else { return html! {} };
    let save = {
        let (settings, i18n) = (settings.clone(), i18n.clone());
        move |wanted: Settings| {
            let (settings, i18n, previous) = (settings.clone(), i18n.clone(), (*settings).clone());
            settings.set(Some(wanted.clone()));
            spawn_local(async move {
                let change = serde_json::json!({ "mode": wanted.mode, "after_days": wanted.after_days });
                match ask_req::call_update_recap_settings(&change).await {
                    Ok(stored) => settings.set(Some(stored)),
                    Err(e) => {
                        settings.set(previous);
                        toast_error(&Dispatch::<NotificationState>::global(), error_text(&i18n, &e));
                    }
                }
            });
        }
    };
    let on_mode = {
        let (save, current) = (save.clone(), current.clone());
        Callback::from(move |e: Event| save(Settings { mode: e.target_unchecked_into::<HtmlSelectElement>().value(), ..current.clone() }))
    };
    let on_days = {
        let current = current.clone();
        Callback::from(move |e: Event| {
            let after_days = e.target_unchecked_into::<HtmlSelectElement>().value().parse().unwrap_or(current.after_days);
            save(Settings { after_days, ..current.clone() });
        })
    };
    let row = |label: &str, about: &str, notice: bool, control: Html| html! {
        <div class="settings-row">
            <div>
                <div class="settings-row-label">{ i18n.t(label) }</div>
                <div class="settings-row-desc">{ i18n.t(about) }</div>
                if notice { <RemoteNotice text="recap.remote_notice" /> }
            </div>
            <div class="settings-row-control">{ control }</div>
        </div>
    };
    let modes = [("off", "recap.mode_off"), ("ask", "recap.mode_ask"), ("auto", "recap.mode_auto")];
    let days = [(1, "recap.after_1"), (3, "recap.after_3"), (7, "recap.after_7"), (14, "recap.after_14")];
    html! {
        <>
            { row("recap.setting", "recap.setting_description", true, html! {
                <select class="select" aria-label={i18n.t("recap.setting")} onchange={on_mode}>
                    { for modes.iter().map(|(mode, label)| html! {
                        <option value={*mode} selected={current.mode == *mode}>{ i18n.t(label) }</option>
                    }) }
                </select>
            }) }
            if current.mode != "off" {
                { row("recap.after", "recap.after_description", false, html! {
                    <select class="select" aria-label={i18n.t("recap.after")} onchange={on_days}>
                        { for days.iter().map(|(days, label)| html! {
                            <option value={days.to_string()} selected={current.after_days == *days}>{ i18n.t(label) }</option>
                        }) }
                    </select>
                }) }
            }
        </>
    }
}
