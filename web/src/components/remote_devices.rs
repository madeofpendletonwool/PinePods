// Remote-devices panel: shows the user's other active devices and what they're
// playing, with advisory transport controls, "Play here" (pull) and "Send here"
// (push this tab's playback). Sends commands over the now-playing WebSocket; the
// target device applies them to its local player.
//
// Split in two: `RemoteDevices` is just the topbar button (desktop layout only),
// while `RemoteDevicesPanel` — the drawer plus the inbound remote-play observer —
// is mounted once regardless of layout, so narrow screens still receive beams and
// the full-screen player can open the drawer via `NowPlayingState::panel_open`.
//
// Speakers and TVs the server plays on (rust-api services/cast) are devices like any other.

use gloo_timers::callback::{Interval, Timeout};
use serde_json::{json, Value};
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;
use yewdux::prelude::*;

use crate::components::audio::on_play_click;
use crate::components::player_ui::{Slider, SpeedControl};
use crate::components::plugin_ui::icon_class;
use crate::components::setting_components::plugin_settings::number;
use crate::components::context::{AppState, UIState};
use crate::requests::now_playing::{
    connect_now_playing_ws,
    send_command, send_playback_to, DeviceControl, NowPlayingDevice, NowPlayingState, PendingRemotePlay, SleepTimer,
};
use crate::requests::notify::{toast_error, toast_info};
use crate::components::context::NotificationState;
use crate::requests::pod_req::{call_get_episode_metadata, EpisodeRequest};
use crate::components::gen_components::{FallbackImage, DEFAULT_EPISODE_ART};
use crate::components::i18n::{use_translation, Translations};

fn fmt_time(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return "00:00".to_string();
    }
    let total = secs as i64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{}:{:02}:{:02}", h, m, s)
    } else {
        format!("{:02}:{:02}", m, s)
    }
}

/// Phosphor icon for a device row, from the free-form `device_type`.
pub fn device_icon(device_type: &str) -> &'static str {
    match device_type.to_ascii_lowercase().as_str() {
        "web" => "ph ph-browser",
        "ios" | "android" | "mobile" => "ph ph-device-mobile",
        "firewood" => "ph ph-terminal-window",
        "speaker" => "ph ph-speaker-hifi",
        "tv" => "ph ph-television",
        _ => "ph ph-monitor",
    }
}

/// Display label for a device row / menu entry.
pub fn device_label(device: &NowPlayingDevice) -> String {
    if device.device_name.is_empty() {
        device.device_type.clone()
    } else {
        device.device_name.clone()
    }
}

/// Topbar button that toggles the devices drawer.
#[function_component(RemoteDevices)]
pub fn remote_devices() -> Html {
    let (np_state, np_dispatch) = use_store::<NowPlayingState>();
    let toggle = Callback::from(move |e: MouseEvent| {
        e.stop_propagation();
        np_dispatch.reduce_mut(|s| s.panel_open = !s.panel_open);
    });
    let (i18n, _) = use_translation();
    let device_count = np_state.devices.len();
    html! {
        <div class="remote-devices">
            <button
                type="button"
                class="iconbtn"
                title={i18n.t("remote_devices.devices")}
                onclick={toggle}
            >
                <i class="ph ph-broadcast text-2xl"></i>
                if device_count > 0 {
                    <span class="nc-bell-badge">
                        { if device_count > 9 { "9+".to_string() } else { device_count.to_string() } }
                    </span>
                }
            </button>
        </div>
    }
}

/// The message for a failed command.
fn failure_key(reason: Option<&str>) -> &'static str {
    match reason {
        None | Some("offline") => "remote_devices.error_offline",
        Some("in_use") => "remote_devices.error_in_use",
        Some("unplayable" | "not_found") => "remote_devices.error_unplayable",
        Some("cannot_reach_server") => "remote_devices.error_cannot_reach_server",
        Some("no_server_address") => "remote_devices.error_no_server_address",
        Some("not_downloaded") => "remote_devices.error_not_downloaded",
        Some("invalid") => "remote_devices.error_invalid",
        Some("unsupported") => "remote_devices.error_unsupported",
        Some("nothing_next") => "remote_devices.error_nothing_next",
        Some(_) => "remote_devices.error_failed",
    }
}

/// A value that lives on another device: shows what the user picks at once, sends it when they
/// stop moving, and goes back to what the device says after a moment, or as soon as it fails.
/// `send` returns the command's id.
#[hook]
fn use_remote_value<T: Clone + PartialEq + 'static>(value: T, wait: u32, send: Callback<T, String>) -> (T, Callback<T>) {
    let picked = use_state(|| None::<T>);
    let sent = use_mut_ref(|| None::<String>);
    let (sending, forgetting) = (use_mut_ref(|| None::<Timeout>), use_mut_ref(|| None::<Timeout>));
    {
        let (picked, sent) = (picked.clone(), sent.clone());
        let failed = use_selector(|s: &NowPlayingState| s.failed_id.clone());
        use_effect_with(failed, move |failed| {
            if failed.is_some() && **failed == *sent.borrow() {
                picked.set(None);
            }
        });
    }
    let change = {
        let picked = picked.clone();
        Callback::from(move |v: T| {
            picked.set(Some(v.clone()));
            *forgetting.borrow_mut() = None;
            // What was sent before doesn't say anything about this one.
            *sent.borrow_mut() = None;
            let (picked, send, sent, forgetting) = (picked.clone(), send.clone(), sent.clone(), forgetting.clone());
            let send = move || {
                *sent.borrow_mut() = Some(send.emit(v));
                *forgetting.borrow_mut() = Some(Timeout::new(2500, move || picked.set(None)));
            };
            if wait == 0 {
                send();
            } else {
                *sending.borrow_mut() = Some(Timeout::new(wait, send));
            }
        })
    };
    ((*picked).clone().unwrap_or(value), change)
}

/// How long a slider rests before what it's at is sent (ms).
const SETTLED: u32 = 250;

#[derive(Properties, PartialEq)]
struct DeviceProps {
    device: NowPlayingDevice,
}

/// Position and length of what a device plays; draggable when it can seek.
#[function_component(RemoteSeek)]
fn remote_seek(DeviceProps { device }: &DeviceProps) -> Html {
    let (i18n, _) = use_translation();
    let tick = use_force_update();
    use_effect_with(device.playing, move |playing| {
        let ticker = playing.then(|| Interval::new(1000, move || tick.force_update()));
        move || drop(ticker)
    });
    let id = device.device_id.clone();
    let send = Callback::from(move |to: f64| {
        send_command(&id, "seek", json!({ "position_sec": to }))
    });
    let (position, change) = use_remote_value(device.position_now(), SETTLED, send);
    html! {
        <div class="rd-seek">
            <span class="rd-time">{ fmt_time(position) }</span>
            if device.duration_sec > 0.0 {
                if device.supports("seek") {
                    <Slider value={position} min={0.0} max={device.duration_sec} step={1.0} on_input={change}
                        label={i18n.t("remote_devices.seek")} value_text={Some(AttrValue::from(fmt_time(position)))} />
                }
                <span class="rd-time">{ fmt_time(device.duration_sec) }</span>
            }
        </div>
    }
}

#[function_component(RemoteVolume)]
fn remote_volume(DeviceProps { device }: &DeviceProps) -> Html {
    let (i18n, _) = use_translation();
    let id = device.device_id.clone();
    let send = Callback::from(move |level: f64| {
        send_command(&id, "volume_set", json!({ "volume_level": level }))
    });
    let (level, change) = use_remote_value(device.volume_level.unwrap_or(0.0), SETTLED, send);
    let muted = device.volume_muted.unwrap_or(false);
    let id = device.device_id.clone();
    let mute = Callback::from(move |e: MouseEvent| {
        e.stop_propagation();
        send_command(&id, "volume_mute", json!({ "muted": !muted }));
    });
    let icon = match level {
        _ if muted => "ph-speaker-x",
        v if v < 1.0 => "ph-speaker-none",
        v if v < 50.0 => "ph-speaker-low",
        _ => "ph-speaker-high",
    };
    html! {
        <div class="rd-volume">
            <button type="button" class="iconbtn" onclick={mute} disabled={!device.supports("volume_mute")}
                title={i18n.t(if muted { "remote_devices.unmute" } else { "remote_devices.mute" })}>
                <i class={classes!("ph", icon)}></i>
            </button>
            <Slider value={level} min={0.0} max={100.0} step={1.0} on_input={change}
                label={i18n.t("remote_devices.volume")} value_text={Some(AttrValue::from(format!("{level:.0}%")))} />
        </div>
    }
}

#[function_component(RemoteSpeed)]
fn remote_speed(DeviceProps { device }: &DeviceProps) -> Html {
    let id = device.device_id.clone();
    let send = Callback::from(move |speed: f64| {
        send_command(&id, "set_speed", json!({ "speed": speed }))
    });
    let (speed, on_change) = use_remote_value(if device.speed > 0.0 { device.speed } else { 1.0 }, SETTLED, send);
    html! { <SpeedControl {speed} {on_change} max={if device.is_speaker() { 2.0 } else { 3.0 }} /> }
}

#[function_component(RemoteSleep)]
fn remote_sleep(DeviceProps { device }: &DeviceProps) -> Html {
    let (i18n, _) = use_translation();
    let open = use_state(|| false);
    let title = i18n.t("remote_devices.sleep_timer");
    let minutes = |n: i64| i18n.t("remote_devices.sleep_minutes").replace("{minutes}", &n.to_string());
    let now = match &device.sleep_timer {
        None => None,
        Some(SleepTimer::Minutes { ends_at }) => Some(minutes((((*ends_at as f64) - js_sys::Date::now() / 1000.0) / 60.0).ceil().max(0.0) as i64)),
        Some(SleepTimer::EndOfEpisode) => Some(i18n.t("remote_devices.sleep_end_of_episode")),
        Some(SleepTimer::Episodes { left }) => Some(left.to_string()),
    };
    let choice = |label: String, args: Value, active: bool| {
        let (open, id) = (open.clone(), device.device_id.clone());
        let onclick = Callback::from(move |_: MouseEvent| {
            send_command(&id, "sleep_timer", args.clone());
            open.set(false);
        });
        html! { <button type="button" class={classes!("pp-chip", active.then_some("is-active"))} {onclick}>{ label }</button> }
    };
    let toggle = {
        let open = open.clone();
        Callback::from(move |_: MouseEvent| open.set(!*open))
    };
    let close = {
        let open = open.clone();
        Callback::from(move |_: MouseEvent| open.set(false))
    };
    let end = matches!(device.sleep_timer, Some(SleepTimer::EndOfEpisode));
    html! {
        <div class="pp-speed">
            <button type="button" class={classes!("pp-pill", (*open || now.is_some()).then_some("is-open"))}
                onclick={toggle} title={title.clone()} aria-label={title.clone()} aria-expanded={open.to_string()}>
                <i class="ph ph-moon"></i>
                if let Some(now) = now { <span>{ now }</span> }
            </button>
            if *open {
                <div class="pp-popover-scrim" onclick={close} />
                <div class="pp-popover rd-sleep" role="dialog" aria-label={title.clone()}>
                    <div class="pp-popover-head"><span>{ title }</span></div>
                    <div class="pp-chips">
                        { for [15, 30, 45, 60].map(|n| choice(minutes(n), json!({ "mode": "minutes", "minutes": n }), false)) }
                    </div>
                    <div class="pp-chips rd-sleep-more">
                        { choice(i18n.t("remote_devices.sleep_end_of_episode"), json!({ "mode": "end_of_episode" }), end) }
                        { choice(i18n.t("remote_devices.sleep_off"), json!({ "mode": "off" }), device.sleep_timer.is_none()) }
                    </div>
                </div>
            }
        </div>
    }
}

/// How many of a device's own controls show before the rest are folded away.
const CONTROLS_SHOWN: usize = 3;

/// Whether this app can draw it.
fn drawable(control: &DeviceControl) -> bool {
    match control.kind.as_str() {
        "toggle" | "button" => true,
        "select" | "multi_select" => !control.options.is_empty(),
        "slider" => control.min.zip(control.max).is_some_and(|(min, max)| min < max),
        _ => false,
    }
}

/// The controls a device brought itself, as many as fit; the rest behind "More controls".
#[function_component(RemoteControls)]
fn remote_controls(DeviceProps { device }: &DeviceProps) -> Html {
    let (i18n, _) = use_translation();
    let open = use_state(|| false);
    let controls: Vec<_> = device.controls.iter().filter(|c| drawable(c)).collect();
    if controls.is_empty() {
        return html! {};
    }
    let few = controls.len() <= CONTROLS_SHOWN;
    // Folding away a single one saves nothing.
    let shown = if few || *open { controls.len() } else { CONTROLS_SHOWN - 1 };
    let toggle = {
        let open = open.clone();
        Callback::from(move |_: MouseEvent| open.set(!*open))
    };
    html! {
        <div class="rd-own">
            { for controls.iter().take(shown).map(|c| html! {
                <RemoteControl key={c.id.clone()} device_id={device.device_id.clone()} control={(*c).clone()} />
            }) }
            if !few {
                <button type="button" class="rd-more" aria-expanded={open.to_string()} onclick={toggle}>
                    <i class={classes!("ph", if *open { "ph-caret-up" } else { "ph-caret-down" })}></i>
                    { i18n.t(if *open { "remote_devices.fewer_controls" } else { "remote_devices.more_controls" }) }
                </button>
            }
        </div>
    }
}

#[derive(Properties, PartialEq)]
struct ControlProps {
    device_id: String,
    control: DeviceControl,
}

/// One control of a device's own. Sends the `control` command.
#[function_component(RemoteControl)]
fn remote_control(ControlProps { device_id, control }: &ControlProps) -> Html {
    let (i18n, _) = use_translation();
    let send = {
        let (device_id, id) = (device_id.clone(), control.id.clone());
        Callback::from(move |value: Value| {
            let args = if value.is_null() { json!({ "id": id }) } else { json!({ "id": id, "value": value }) };
            send_command(&device_id, "control", args)
        })
    };
    let wait = if control.kind == "slider" { SETTLED } else { 0 };
    let press = send.clone();
    let (value, change) = use_remote_value(control.value.clone().unwrap_or(Value::Null), wait, send);
    let label = &control.label;
    let icon = control.icon.as_ref().map(|name| html! { <i class={classes!("ph", icon_class(Some(name)))} aria-hidden="true"></i> });
    let name = html! { <span class="rd-own-name" title={label.clone()}>{ icon.clone() }<span>{ label }</span></span> };

    match control.kind.as_str() {
        "toggle" => {
            let on = value.as_bool().unwrap_or(false);
            let onchange = Callback::from(move |_: Event| change.emit(json!(!on)));
            html! {
                <label class="rd-own-row">
                    { name }
                    <span class="toggle">
                        <input type="checkbox" role="switch" checked={on} aria-label={label.clone()} {onchange} />
                        <span class="toggle-track"><span class="toggle-thumb"></span></span>
                    </span>
                </label>
            }
        }
        "select" => {
            let chosen = value.as_str().unwrap_or_default().to_string();
            let known = control.options.iter().any(|o| o.value == chosen);
            let onchange = Callback::from(move |e: Event| {
                let picked = e.target_unchecked_into::<web_sys::HtmlSelectElement>().value();
                if !picked.is_empty() {
                    change.emit(json!(picked));
                }
            });
            html! {
                <label class="rd-own-row">
                    { name }
                    <span class="rd-select">
                        <select aria-label={label.clone()} {onchange}>
                            if !known { <option value="" selected={true} disabled={true}>{ i18n.t("remote_devices.not_known") }</option> }
                            { for control.options.iter().map(|o| html! {
                                <option key={o.value.clone()} value={o.value.clone()} selected={o.value == chosen}>{ &o.label }</option>
                            }) }
                        </select>
                        <i class="ph ph-caret-down" aria-hidden="true"></i>
                    </span>
                </label>
            }
        }
        "slider" => {
            let (min, max) = (control.min.unwrap_or(0.0), control.max.unwrap_or(100.0));
            let now = value.as_f64();
            let text = now.map_or("–".to_string(), |n| n.to_string());
            html! {
                <div class="rd-own-row">
                    { name }
                    <Slider value={now.unwrap_or(min)} {min} {max} step={control.step.filter(|s| *s > 0.0).unwrap_or(1.0)}
                        on_input={change.reform(number)} label={label.clone()} value_text={Some(AttrValue::from(text.clone()))} />
                    <span class="rd-time rd-own-value">{ text }</span>
                </div>
            }
        }
        "multi_select" => {
            let chosen: Vec<String> = value.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect();
            html! {
                <div class="rd-own-stack" role="group" aria-label={label.clone()}>
                    { name }
                    <div class="rd-choices">
                        { for control.options.iter().map(|o| {
                            let on = chosen.contains(&o.value);
                            // In the order of the options, whatever order they were picked in.
                            let next: Vec<_> = control.options.iter().map(|p| &p.value)
                                .filter(|v| if **v == o.value { !on } else { chosen.contains(v) }).cloned().collect();
                            let change = change.clone();
                            let onclick = Callback::from(move |_: MouseEvent| change.emit(json!(next)));
                            html! {
                                <button type="button" key={o.value.clone()} class={classes!("rd-choice", on.then_some("is-on"))} aria-pressed={on.to_string()} {onclick}>
                                    if on { <i class="ph ph-check" aria-hidden="true"></i> }<span>{ &o.label }</span>
                                </button>
                            }
                        }) }
                    </div>
                </div>
            }
        }
        _ => {
            let onclick = Callback::from(move |_: MouseEvent| {
                press.emit(Value::Null);
            });
            html! {
                <button type="button" class="pp-pill rd-own-button" title={label.clone()} {onclick}>{ icon }<span>{ label }</span></button>
            }
        }
    }
}

/// A button that sends one command, if the device knows it.
fn command_button(device: &NowPlayingDevice, action: &'static str, args: Value, icon: &'static str, title: String, class: &'static str) -> Html {
    if !device.supports(action) {
        return html! {};
    }
    let id = device.device_id.clone();
    let onclick = Callback::from(move |e: MouseEvent| {
        e.stop_propagation();
        send_command(&id, action, args.clone());
    });
    html! {
        // type="button": a bare <button> defaults to submit.
        <button type="button" {class} title={title.clone()} aria-label={title} {onclick}><i class={classes!("ph", icon)}></i></button>
    }
}

/// Back, play or pause, forward, next.
fn transport(device: &NowPlayingDevice, i18n: &Translations, class: &'static str) -> Html {
    let skip = |key: &str, seconds: i32| i18n.t(key).replace("{seconds}", &seconds.to_string());
    let (action, icon) = if device.playing { ("pause", "ph-pause") } else { ("play", "ph-play") };
    let play_label = i18n.t(if device.playing { "remote_devices.pause" } else { "remote_devices.play" });
    html! {
        <>
            { command_button(device, "skip_back", json!({ "seconds": 15 }), "ph-arrow-counter-clockwise", skip("remote_devices.skip_back", 15), class) }
            { command_button(device, action, json!({}), icon, play_label, class) }
            { command_button(device, "skip_forward", json!({ "seconds": 30 }), "ph-arrow-clockwise", skip("remote_devices.skip_forward", 30), class) }
            { command_button(device, "next", json!({}), "ph-skip-forward", i18n.t("remote_devices.next_episode"), class) }
        </>
    }
}

#[derive(Properties, PartialEq)]
struct DeviceRowProps {
    device: NowPlayingDevice,
    /// Something plays in this tab that could be sent over.
    local_playing: bool,
    on_play_here: Callback<NowPlayingDevice>,
    on_send_here: Callback<NowPlayingDevice>,
}

/// One device in the drawer. Only shows what the device says it can do.
#[function_component(DeviceRow)]
fn device_row(props: &DeviceRowProps) -> Html {
    let (i18n, _) = use_translation();
    let device = &props.device;
    // Connected but nothing loaded: listed so it can be a target.
    let is_idle = device.episode_id == 0;
    let label = device_label(device);
    let can_send_here = props.local_playing && device.supports("play_episode");
    let state = match device {
        d if d.in_use => "remote_devices.in_use",
        _ if is_idle => "remote_devices.idle",
        d if d.playing => "remote_devices.playing",
        _ => "remote_devices.paused",
    };
    let emit = |callback: &Callback<NowPlayingDevice>| {
        let (callback, device) = (callback.clone(), device.clone());
        Callback::from(move |_: MouseEvent| callback.emit(device.clone()))
    };
    let (has_volume, has_speed, has_sleep) = (
        device.supports("volume_set") && device.volume_level.is_some(),
        !is_idle && device.is_speaker() && device.supports("set_speed"),
        !is_idle && device.supports("sleep_timer"),
    );
    html! {
        <div class="rd-row">
            <div class="rd-row-top">
                <span class="rd-name"><i class={ device_icon(&device.device_type) }></i><span>{ &label }</span></span>
                <span class={classes!("rd-state", device.playing.then_some("is-playing"))}>{ i18n.t(state) }</span>
            </div>
            if !is_idle {
                <span class="rd-track">{ &device.title }</span>
                <RemoteSeek device={device.clone()} />
            }
            if !is_idle || can_send_here {
                <div class="rd-controls">
                    if !is_idle {
                        { transport(device, &i18n, "iconbtn") }
                        { command_button(device, "stop", json!({}), "ph-stop", i18n.t("remote_devices.stop"), "iconbtn") }
                    }
                    <div class="rd-actions">
                        if can_send_here {
                            <button type="button" class="rd-play-here" onclick={emit(&props.on_send_here)}>
                                <i class="ph ph-arrow-square-out mr-1"></i>{ i18n.t("remote_devices.send_here").replace("{name}", &label) }
                            </button>
                        }
                        if !is_idle {
                            <button type="button" class="rd-play-here" onclick={emit(&props.on_play_here)}>
                                <i class="ph ph-monitor-play mr-1"></i>{ i18n.t("remote_devices.play_here") }
                            </button>
                        }
                    </div>
                </div>
            }
            if has_volume || has_speed || has_sleep {
                <div class="rd-extras">
                    if has_volume { <RemoteVolume device={device.clone()} /> }
                    if has_speed { <RemoteSpeed device={device.clone()} /> }
                    if has_sleep { <RemoteSleep device={device.clone()} /> }
                </div>
            }
            <RemoteControls device={device.clone()} />
        </div>
    }
}

/// The player bar while a speaker or TV plays: the same bar, with the device's controls. The
/// rest is in the drawer, which it opens.
#[function_component(SpeakerBar)]
fn speaker_bar(DeviceProps { device }: &DeviceProps) -> Html {
    let (i18n, _) = use_translation();
    // Not the player's own class: when one bar replaces the other, it would be taken off again.
    use_effect_with((), |_| {
        let body = || web_sys::window().and_then(|w| w.document()).and_then(|d| d.body());
        if let Some(body) = body() {
            body.class_list().add_1("speaker-bar-active").ok();
        }
        move || {
            if let Some(body) = body() {
                body.class_list().remove_1("speaker-bar-active").ok();
            }
        }
    });
    let open = Callback::from(|_: MouseEvent| Dispatch::<NowPlayingState>::global().reduce_mut(|s| s.panel_open = true));
    let devices = i18n.t("remote_devices.devices");
    let (action, icon, play_key) = if device.playing { ("pause", "ph-pause", "remote_devices.pause") } else { ("play", "ph-play", "remote_devices.play") };
    html! {
        <div class="audio-player rd-bar">
            <div class="player-bar">
                <div class="player-left" onclick={open.clone()} title={devices.clone()}>
                    <div class="artwork-container">
                        <FallbackImage src={device.artwork_url.clone()} fallback={DEFAULT_EPISODE_ART} alt={device.title.clone()} class={Some("artwork".to_string())} />
                    </div>
                    <div class="player-info">
                        <div class="player-title">{ &device.title }</div>
                        <div class="player-subtitle rd-on">
                            <i class={device_icon(&device.device_type)}></i>
                            { i18n.t("remote_devices.on_device").replace("{name}", &device_label(device)) }
                        </div>
                    </div>
                </div>
                <div class="player-center">
                    <div class="player-buttons">{ transport(device, &i18n, "player-btn") }</div>
                    <RemoteSeek device={device.clone()} />
                </div>
                <div class="player-right">
                    if device.volume_level.is_some() && device.supports("volume_set") {
                        <div class="pp-hover-only pp-bar-volume"><RemoteVolume device={device.clone()} /></div>
                    }
                    { command_button(device, action, json!({}), icon, i18n.t(play_key), "player-btn pp-phone-only") }
                    <button type="button" class="player-btn" title={devices.clone()} aria-label={devices} onclick={open}>
                        <i class="ph ph-broadcast"></i>
                    </button>
                </div>
            </div>
        </div>
    }
}

/// The devices drawer + the observer that starts inbound remote plays on this
/// device. Mount exactly once, outside any responsive branch.
#[function_component(RemoteDevicesPanel)]
pub fn remote_devices_panel() -> Html {
    let (np_state, np_dispatch) = use_store::<NowPlayingState>();
    let (app_state, _) = use_store::<AppState>();
    let (ui_state, ui_dispatch) = use_store::<UIState>();
    let notif_dispatch = Dispatch::<NotificationState>::global();
    let open = np_state.panel_open;
    // Only the fact that something is playing here matters for "Send here".
    let local_playing = ui_state.currently_playing.is_some();

    let (i18n, _) = use_translation();
    let i18n_sent_to = i18n.t("remote_devices.sent_to").to_string();
    let i18n_other_devices = i18n.t("remote_devices.other_devices").to_string();
    let i18n_no_other_devices = i18n.t("remote_devices.no_other_devices").to_string();
    let i18n_no_devices_description = i18n.t("remote_devices.no_devices_description").to_string();

    // Open the persistent now-playing socket once credentials are available.
    let creds = app_state.auth_details.as_ref().zip(app_state.user_details.as_ref()).and_then(|(ad, ud)| {
        Some((ad.server_name.clone(), ud.UserID, ad.api_key.clone()?))
    });
    use_effect_with(creds, move |creds| {
        if let Some((server_name, user_id, api_key)) = creds.clone() {
            connect_now_playing_ws(server_name, user_id, api_key);
        }
    });

    // Observe "Play here" / inbound remote-play requests and start playback on THIS
    // device. This lives here (not in AudioPlayer) because AudioPlayer only mounts
    // once something is already playing locally — an idle tab must still be able to
    // START remote playback, and this component is always mounted in the topbar.
    {
        let np_dispatch = np_dispatch.clone();
        let server_name = app_state
            .auth_details
            .as_ref()
            .map(|ad| ad.server_name.clone());
        let api_key = app_state.auth_details.as_ref().map(|ad| ad.api_key.clone());
        let user_id = app_state.user_details.as_ref().map(|ud| ud.UserID);
        let ui_dispatch = ui_dispatch.clone();
        let ui_state = ui_state.clone();
        use_effect_with(np_state.pending_remote_play.clone(), move |pending| {
            if let Some(pending) = pending.clone() {
                let ep_id = pending.episode_id;
                let is_youtube = pending.is_youtube;
                let resume_pos_sec = pending.resume_pos_sec;
                // Clear immediately so it fires once.
                np_dispatch.reduce_mut(|s| s.pending_remote_play = None);
                if let (Some(server_name), Some(Some(api_key)), Some(user_id)) =
                    (server_name.clone(), api_key.clone(), user_id)
                {
                    let ui_dispatch = ui_dispatch.clone();
                    let ui_state = ui_state.clone();
                    spawn_local(async move {
                        let req = EpisodeRequest {
                            episode_id: ep_id,
                            user_id,
                            person_episode: false,
                            is_youtube,
                        };
                        match call_get_episode_metadata(&server_name, Some(api_key.clone()), &req)
                            .await
                        {
                            Ok(mut ep) => {
                                // Resume where the source device left off: on_play_click
                                // starts at episode.listenduration, so override it with the
                                // handed-off live position (fresher than the server's).
                                if let Some(pos) = resume_pos_sec {
                                    if pos.is_finite() && pos > 0.0 {
                                        ep.listenduration = pos as i32;
                                    }
                                }
                                on_play_click(
                                    ep,
                                    api_key,
                                    user_id,
                                    server_name,
                                    ui_dispatch,
                                    ui_state,
                                    false,
                                    false,
                                    None,
                                )
                                .emit(MouseEvent::new("click").unwrap());
                            }
                            Err(e) => web_sys::console::warn_1(
                                &format!("remote play_episode failed: {:?}", e).into(),
                            ),
                        }
                    });
                }
            }
            || ()
        });
    }

    let close = {
        let np_dispatch = np_dispatch.clone();
        Callback::from(move |_: MouseEvent| np_dispatch.reduce_mut(|s| s.panel_open = false))
    };
    // Stop clicks inside the panel from bubbling to the topbar / closing it.
    let stop = Callback::from(|e: MouseEvent| e.stop_propagation());

    let on_play_here = {
        let np_dispatch = np_dispatch.clone();
        Callback::from(move |device: NowPlayingDevice| {
            // Not in two places at once. A speaker is freed for others; an app keeps its place.
            if device.supports("stop") {
                send_command(&device.device_id, "stop", json!({}));
            } else if device.playing && device.supports("pause") {
                send_command(&device.device_id, "pause", json!({}));
            }
            // The effect above fetches the episode and starts it here, at the live position
            // rather than the older one the server has.
            np_dispatch.reduce_mut(|s| {
                s.pending_remote_play = Some(PendingRemotePlay {
                    episode_id: device.episode_id,
                    is_youtube: device.is_youtube,
                    resume_pos_sec: Some(device.position_now()),
                })
            });
        })
    };
    let on_send_here = {
        let (np_dispatch, notif_dispatch) = (np_dispatch.clone(), notif_dispatch.clone());
        Callback::from(move |device: NowPlayingDevice| {
            if send_playback_to(&device.device_id) {
                toast_info(&notif_dispatch, i18n_sent_to.replace("{name}", &device_label(&device)));
                np_dispatch.reduce_mut(|s| s.panel_open = false);
            }
        })
    };

    // Say why a command failed, whatever page sent it.
    {
        let (np_dispatch, i18n) = (np_dispatch.clone(), i18n.clone());
        use_effect_with(np_state.failed_command.clone(), move |failed| {
            if let Some((name, reason)) = failed {
                np_dispatch.reduce_mut(|s| s.failed_command = None);
                let name = if name.is_empty() { i18n.t("remote_devices.that_device") } else { name.clone() };
                toast_error(&notif_dispatch, i18n.t(failure_key(reason.as_deref())).replace("{name}", &name));
            }
        });
    }

    // A speaker or TV has no app of its own, so while nothing plays here the player bar is its.
    let speaker = (!local_playing).then(|| np_state.devices.iter().find(|d| d.is_speaker() && d.episode_id != 0).cloned()).flatten();

    html! {
        <>
            if let Some(device) = speaker {
                <SpeakerBar {device} />
            }
            // Scrim + panel stay mounted; `.is-open` drives the two-way CSS
            // transition (mirrors the Activity drawer) so closing animates too.
            <div class={classes!("nc-scrim", open.then_some("is-open"))} onclick={close.clone()}></div>
            <div class={classes!("nc-panel", "nc-form-drawer", open.then_some("is-open"))}
                 data-density="compact" onclick={stop}>
                <div class="nc-header">
                    <h3 class="nc-h-title">{ &i18n_other_devices }</h3>
                    <div class="nc-h-spacer"></div>
                    <button type="button" class="nc-h-btn" title={i18n.t("remote_devices.close")} onclick={close.clone()}>
                        <i class="ph ph-arrow-line-right"></i>
                    </button>
                </div>
                <div class="nc-body">
                    if np_state.devices.is_empty() {
                        <div class="nc-empty">
                            <span class="nc-empty-ico"><i class="ph ph-broadcast"></i></span>
                            <div class="nc-empty-t">{ &i18n_no_other_devices }</div>
                            <div class="nc-empty-s">{ &i18n_no_devices_description }</div>
                        </div>
                    } else {
                        { for np_state.devices.iter().map(|d| html! {
                            <DeviceRow key={d.device_id.clone()} device={d.clone()} {local_playing}
                                on_play_here={on_play_here.clone()} on_send_here={on_send_here.clone()} />
                        }) }
                    }
                </div>
            </div>
        </>
    }
}
