//! The devices one plugin connection brings: what the plugin may say, what it's told, and the
//! state in between. The socket is in [`crate::handlers::plugin_devices`].
//!
//! Nothing a plugin says is shown as it is: names are cleaned, numbers bounded, capabilities
//! limited to the actions the apps know, and an episode's title and artwork are the server's own.

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::oneshot;

use crate::handlers::nowplaying::SpeakerCommand;
use crate::models::{NowPlayingSnapshot, SleepTimer};
use crate::services::cast::driver::clean_text;

/// What the apps can ask of a device.
pub const ACTIONS: &[&str] = &[
    "play", "pause", "stop", "seek", "skip_forward", "skip_back", "set_speed", "play_episode", "next", "volume_set", "volume_mute", "sleep_timer",
];

/// Why a command failed, as far as the apps have words for it.
const REASONS: &[&str] = &["offline", "in_use", "unplayable", "not_found", "not_downloaded", "cannot_reach_server", "no_server_address", "nothing_next", "refused"];

pub const MAX_DEVICES: usize = 100;
pub const MAX_FRAME: usize = 16 * 1024;
const MAX_ID: usize = 100;
const MAX_NAME: usize = 100;
const MAX_ARGS: usize = 4 * 1024;
/// Commands a device may leave unanswered before it's given no more.
const MAX_PENDING: usize = 32;
/// How long an episode that wasn't found isn't looked for again.
const FORGET_MISSING: Duration = Duration::from_secs(30);

// ---- the protocol ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PluginMsg {
    /// Add a device, or change its name, type or capabilities.
    Register {
        device_id: String,
        name: String,
        #[serde(default)]
        device_type: String,
        #[serde(default)]
        capabilities: Vec<String>,
    },
    Unregister { device_id: String },
    Report(Report),
    /// How a command went.
    Result {
        cmd_id: String,
        ok: bool,
        #[serde(default)]
        reason: Option<String>,
    },
}

/// Everything about a device's playback; what's left out isn't known.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Report {
    pub device_id: String,
    /// 0: nothing of ours is playing.
    #[serde(default)]
    pub episode_id: i32,
    #[serde(default)]
    pub is_youtube: bool,
    pub position_sec: Option<f64>,
    pub duration_sec: Option<f64>,
    #[serde(default)]
    pub playing: bool,
    pub speed: Option<f64>,
    pub volume_level: Option<f64>,
    pub volume_muted: Option<bool>,
    pub sleep_timer: Option<SleepTimer>,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMsg {
    Ready { protocol: u32, actions: &'static [&'static str], max_devices: usize, max_message_bytes: usize },
    Registered { device_id: String, relay_id: String, capabilities: Vec<&'static str> },
    Command { cmd_id: String, device_id: String, action: String, args: Value },
    Error {
        code: Problem,
        #[serde(skip_serializing_if = "Option::is_none")]
        device_id: Option<String>,
        detail: &'static str,
    },
}

impl ServerMsg {
    pub fn ready() -> Self {
        ServerMsg::Ready { protocol: 1, actions: ACTIONS, max_devices: MAX_DEVICES, max_message_bytes: MAX_FRAME }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Problem {
    InvalidMessage,
    InvalidDevice,
    UnknownDevice,
    UnknownEpisode,
    ServerError,
}

impl Problem {
    pub fn about(self, device_id: Option<&str>) -> ServerMsg {
        let detail = match self {
            Problem::InvalidMessage => "not a message this server knows",
            Problem::InvalidDevice => "device_id must be 1-100 visible ASCII characters and name must not be empty",
            Problem::UnknownDevice => "register the device first",
            Problem::UnknownEpisode => "the user has no such episode",
            Problem::ServerError => "try again",
        };
        ServerMsg::Error { code: self, device_id: device_id.map(str::to_string), detail }
    }
}

// ---- limits ---------------------------------------------------------------------------------

/// Lets `burst` messages through at once and `rate` a second after that.
pub struct Allowance {
    left: f64,
    at: Instant,
    rate: f64,
    burst: f64,
}

impl Allowance {
    pub fn new(rate: f64, burst: f64, now: Instant) -> Self {
        Self { left: burst, at: now, rate, burst }
    }

    pub fn take(&mut self, now: Instant) -> bool {
        self.left = (self.left + now.saturating_duration_since(self.at).as_secs_f64() * self.rate).min(self.burst);
        self.at = now;
        if self.left < 1.0 {
            return false;
        }
        self.left -= 1.0;
        true
    }
}

// ---- the devices ----------------------------------------------------------------------------

/// What the server knows about the episode on a device.
#[derive(Debug, Clone, PartialEq)]
pub struct Episode {
    pub episode_id: i32,
    pub title: String,
    pub artwork: String,
    pub duration: f64,
}

/// The last episode looked up for a device; `None` if the user has no such one.
struct Lookup {
    asked: (i32, bool),
    found: Option<Episode>,
    at: Instant,
}

pub struct Device {
    pub relay_id: String,
    /// Its registration with the relay.
    pub conn_id: u64,
    name: String,
    device_type: &'static str,
    capabilities: Vec<&'static str>,
    lookup: Option<Lookup>,
    report: Report,
}

struct Pending {
    device_id: String,
    reply: oneshot::Sender<Result<(), &'static str>>,
}

/// What to do with a registration.
#[derive(Debug, PartialEq)]
pub enum Registration {
    New,
    Changed,
    TooMany,
    Invalid,
}

pub struct Devices {
    prefix: String,
    devices: BTreeMap<String, Device>,
    /// Commands the plugin hasn't answered, by `cmd_id`.
    pending: HashMap<String, Pending>,
}

/// What every relay id of a plugin's devices starts with.
pub fn relay_prefix(plugin_id: i32) -> String {
    format!("plugin:{plugin_id}:")
}

fn valid_id(id: &str) -> bool {
    (1..=MAX_ID).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_graphic())
}

fn known_actions(claimed: &[String]) -> Vec<&'static str> {
    ACTIONS.iter().copied().filter(|a| claimed.iter().any(|c| c == a)).collect()
}

fn known_reason(reason: Option<&str>) -> &'static str {
    REASONS.iter().copied().find(|r| Some(*r) == reason).unwrap_or("refused")
}

/// A name as the apps may show it, without characters that turn text around.
fn clean_name(raw: &str) -> String {
    let kept: String = raw.chars().filter(|c| !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')).collect();
    clean_text(&kept, MAX_NAME)
}

/// Seconds in anything that could be an episode.
fn seconds(value: Option<f64>) -> f64 {
    value.filter(|v| v.is_finite()).unwrap_or(0.0).clamp(0.0, 1e7)
}

fn sane_timer(timer: SleepTimer, now: i64) -> Option<SleepTimer> {
    match timer {
        SleepTimer::Minutes { ends_at } => (now..=now + 24 * 3600).contains(&ends_at).then_some(timer),
        SleepTimer::Episodes { left } => (1..=100).contains(&left).then_some(timer),
        SleepTimer::EndOfEpisode => Some(timer),
    }
}

impl Devices {
    pub fn new(plugin_id: i32) -> Self {
        Self { prefix: relay_prefix(plugin_id), devices: BTreeMap::new(), pending: HashMap::new() }
    }

    pub fn get_mut(&mut self, device_id: &str) -> Option<&mut Device> {
        self.devices.get_mut(device_id)
    }

    pub fn register(&mut self, device_id: &str, name: &str, device_type: &str, capabilities: &[String]) -> Registration {
        let name = clean_name(name);
        if !valid_id(device_id) || name.is_empty() {
            return Registration::Invalid;
        }
        // The apps treat these two as devices the server controls.
        let device_type = if device_type.eq_ignore_ascii_case("tv") { "TV" } else { "Speaker" };
        let capabilities = known_actions(capabilities);
        if let Some(device) = self.devices.get_mut(device_id) {
            (device.name, device.device_type, device.capabilities) = (name, device_type, capabilities);
            return Registration::Changed;
        }
        if self.devices.len() >= MAX_DEVICES {
            return Registration::TooMany;
        }
        let relay_id = format!("{}{device_id}", self.prefix);
        self.devices.insert(device_id.to_string(), Device { relay_id, conn_id: 0, name, device_type, capabilities, lookup: None, report: Report::default() });
        Registration::New
    }

    pub fn registered(&self, device_id: &str) -> Option<ServerMsg> {
        let d = self.devices.get(device_id)?;
        Some(ServerMsg::Registered { device_id: device_id.to_string(), relay_id: d.relay_id.clone(), capabilities: d.capabilities.clone() })
    }

    /// Forget a device. Whoever waits for it is told it's offline.
    pub fn remove(&mut self, device_id: &str) -> Option<Device> {
        self.pending.retain(|_, p| p.device_id != device_id);
        self.devices.remove(device_id)
    }

    /// Forget all of them.
    pub fn take_all(&mut self) -> Vec<Device> {
        self.pending.clear();
        std::mem::take(&mut self.devices).into_values().collect()
    }

    pub fn ids(&self) -> Vec<String> {
        self.devices.keys().cloned().collect()
    }

    /// Hand a command to the plugin. One that's refused here is answered here.
    pub fn command(&mut self, command: SpeakerCommand) -> Option<ServerMsg> {
        let SpeakerCommand { device_id: relay_id, action, args, reply, .. } = command;
        // The ones nobody waits for any more.
        self.pending.retain(|_, p| !p.reply.is_closed());
        let device_id = relay_id.strip_prefix(&self.prefix).unwrap_or_default();
        let refusal = match self.devices.get(device_id) {
            None => Some("offline"),
            Some(d) if !d.capabilities.contains(&action.as_str()) => Some("unsupported"),
            _ if args.to_string().len() > MAX_ARGS => Some("invalid"),
            _ if self.pending.values().filter(|p| p.device_id == device_id).count() >= MAX_PENDING => Some("refused"),
            _ => None,
        };
        if let Some(reason) = refusal {
            let _ = reply.send(Err(reason));
            return None;
        }
        // Never one that an earlier connection may still answer.
        let cmd_id = uuid::Uuid::new_v4().simple().to_string();
        self.pending.insert(cmd_id.clone(), Pending { device_id: device_id.to_string(), reply });
        Some(ServerMsg::Command { cmd_id, device_id: device_id.to_string(), action, args })
    }

    /// Pass on how a command went. False if nobody waits for that.
    pub fn result(&mut self, cmd_id: &str, ok: bool, reason: Option<&str>) -> bool {
        let Some(pending) = self.pending.remove(cmd_id) else { return false };
        pending.reply.send(if ok { Ok(()) } else { Err(known_reason(reason)) }).is_ok()
    }
}

impl Device {
    /// Whether the episode of a report has to be looked up first.
    pub fn needs_lookup(&self, report: &Report, now: Instant) -> bool {
        report.episode_id > 0
            && !self.lookup.as_ref().is_some_and(|l| {
                l.asked == (report.episode_id, report.is_youtube) && (l.found.is_some() || now.saturating_duration_since(l.at) < FORGET_MISSING)
            })
    }

    pub fn looked_up(&mut self, asked: (i32, bool), found: Option<Episode>, now: Instant) {
        self.lookup = Some(Lookup { asked, found, at: now });
    }

    /// Take over a report. False if the user has no such episode; the device is then shown idle.
    pub fn reported(&mut self, report: Report) -> bool {
        self.report = report;
        self.report.episode_id == 0 || self.episode().is_some()
    }

    fn episode(&self) -> Option<&Episode> {
        let lookup = self.lookup.as_ref()?;
        lookup.found.as_ref().filter(|_| lookup.asked == (self.report.episode_id, self.report.is_youtube))
    }

    /// The device as the user's apps see it.
    pub fn snapshot(&self, now: i64) -> NowPlayingSnapshot {
        let r = &self.report;
        let mut s = NowPlayingSnapshot {
            device_id: self.relay_id.clone(),
            device_name: self.name.clone(),
            device_type: self.device_type.to_string(),
            speed: 1.0,
            capabilities: self.capabilities.iter().map(|c| c.to_string()).collect(),
            volume_level: r.volume_level.filter(|v| v.is_finite()).map(|v| v.clamp(0.0, 100.0)),
            volume_muted: r.volume_muted,
            ..Default::default()
        };
        if s.capabilities.is_empty() {
            // Not empty: apps take that for "everything".
            s.capabilities = vec!["none".into()];
        }
        if let Some(episode) = self.episode() {
            s.episode_id = episode.episode_id;
            s.is_youtube = r.is_youtube;
            s.title = episode.title.clone();
            s.artwork_url = episode.artwork.clone();
            s.duration_sec = Some(seconds(r.duration_sec)).filter(|d| *d > 0.0).unwrap_or(episode.duration);
            s.position_sec = seconds(r.position_sec);
            if s.duration_sec > 0.0 {
                s.position_sec = s.position_sec.min(s.duration_sec);
            }
            s.playing = r.playing;
            s.speed = r.speed.filter(|v| v.is_finite() && *v > 0.0).unwrap_or(1.0).clamp(0.1, 10.0);
            s.sleep_timer = r.sleep_timer.and_then(|t| sane_timer(t, now));
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn caps(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn with_kitchen(capabilities: &[&str]) -> Devices {
        let mut d = Devices::new(7);
        assert_eq!(d.register("kitchen", "Kitchen", "speaker", &caps(capabilities)), Registration::New);
        d
    }

    type Answer = oneshot::Receiver<Result<(), &'static str>>;

    fn ask(d: &mut Devices, relay_id: &str, action: &str, args: Value) -> (Option<ServerMsg>, Answer) {
        let (reply, answer) = oneshot::channel();
        (d.command(SpeakerCommand { user_id: 1, device_id: relay_id.into(), action: action.into(), args, reply }), answer)
    }

    fn cmd_id(msg: Option<ServerMsg>) -> String {
        match msg {
            Some(ServerMsg::Command { cmd_id, .. }) => cmd_id,
            other => panic!("no command: {other:?}"),
        }
    }

    fn report(value: Value) -> Report {
        match serde_json::from_value(value).unwrap() {
            PluginMsg::Report(r) => r,
            other => panic!("{other:?}"),
        }
    }

    fn episode(id: i32) -> Episode {
        Episode { episode_id: id, title: "Ours".into(), artwork: "https://x.example/a.png".into(), duration: 600.0 }
    }

    #[test]
    fn messages_are_told_apart_by_type() {
        let parse = |v: Value| serde_json::from_value::<PluginMsg>(v);
        assert!(matches!(parse(json!({ "type": "register", "device_id": "a", "name": "A" })), Ok(PluginMsg::Register { .. })));
        assert!(matches!(parse(json!({ "type": "unregister", "device_id": "a" })), Ok(PluginMsg::Unregister { .. })));
        assert!(matches!(parse(json!({ "type": "result", "cmd_id": "1", "ok": true, "extra": 1 })), Ok(PluginMsg::Result { ok: true, .. })));
        let r = report(json!({ "type": "report", "device_id": "a", "episode_id": 3, "sleep_timer": { "mode": "episodes", "left": 2 }, "volume_level": null }));
        assert_eq!((r.sleep_timer, r.volume_level), (Some(SleepTimer::Episodes { left: 2 }), None));
        assert!(parse(json!({ "type": "report" })).is_err());
        assert!(parse(json!({ "type": "devices" })).is_err());
    }

    #[test]
    fn a_device_lives_under_its_plugin() {
        let mut d = with_kitchen(&["play"]);
        let Some(ServerMsg::Registered { relay_id, .. }) = d.registered("kitchen") else { panic!() };
        assert_eq!(relay_id, "plugin:7:kitchen");
        d.register("cast:1", "x", "", &[]);
        assert_eq!(d.get_mut("cast:1").unwrap().relay_id, "plugin:7:cast:1");
        for id in ["", "a b", "a\nb", "küche", &"x".repeat(MAX_ID + 1)] {
            assert_eq!(d.register(id, "x", "", &[]), Registration::Invalid, "{id:?}");
        }
        assert_eq!(d.register("y", " \u{202e}\n ", "", &[]), Registration::Invalid, "no name");
    }

    #[test]
    fn names_types_and_capabilities_are_ours() {
        let mut d = Devices::new(1);
        d.register("a", &format!("Kit\u{202e}ch\u{7}en{}", "n".repeat(300)), "<script>", &caps(&["pause", "format_disk", "play", "play"]));
        let s = d.get_mut("a").unwrap().snapshot(0);
        assert!(s.device_name.starts_with("Kitchen") && s.device_name.len() == MAX_NAME, "{}", s.device_name);
        assert_eq!((s.device_type.as_str(), s.capabilities), ("Speaker", caps(&["play", "pause"])));
        assert_eq!(d.register("a", "Den", "tv", &caps(&["format_disk"])), Registration::Changed);
        let s = d.get_mut("a").unwrap().snapshot(0);
        assert_eq!((s.device_name.as_str(), s.device_type.as_str(), s.capabilities), ("Den", "TV", caps(&["none"])));
    }

    #[test]
    fn devices_are_limited() {
        let mut d = Devices::new(1);
        for i in 0..MAX_DEVICES {
            assert_eq!(d.register(&i.to_string(), "x", "", &[]), Registration::New);
        }
        assert_eq!(d.register("more", "x", "", &[]), Registration::TooMany);
        assert_eq!(d.register("0", "renamed", "", &[]), Registration::Changed);
        assert!(d.remove("0").is_some());
        assert_eq!(d.register("more", "x", "", &[]), Registration::New);
    }

    #[test]
    fn a_result_answers_its_command_once() {
        let mut d = with_kitchen(&["pause"]);
        let (sent, mut answer) = ask(&mut d, "plugin:7:kitchen", "pause", json!({}));
        let id = cmd_id(sent);
        assert!(!d.result("made-up", true, None));
        assert!(d.result(&id, true, Some("ignored")));
        assert_eq!(answer.try_recv(), Ok(Ok(())));
        assert!(!d.result(&id, false, None), "a second answer");
    }

    #[test]
    fn a_late_result_is_ignored() {
        let mut d = with_kitchen(&["pause"]);
        let (sent, answer) = ask(&mut d, "plugin:7:kitchen", "pause", json!({}));
        drop(answer);
        assert!(!d.result(&cmd_id(sent), true, None));
    }

    #[test]
    fn only_known_reasons_get_through() {
        let mut d = with_kitchen(&["next"]);
        for (said, told) in [(Some("nothing_next"), "nothing_next"), (Some("<b>pwned</b>"), "refused"), (None, "refused")] {
            let (sent, mut answer) = ask(&mut d, "plugin:7:kitchen", "next", json!({}));
            d.result(&cmd_id(sent), false, said);
            assert_eq!(answer.try_recv(), Ok(Err(told)));
        }
    }

    #[test]
    fn what_a_device_cant_do_never_reaches_the_plugin() {
        let mut d = with_kitchen(&["pause"]);
        let mut refused = |id: &str, action: &str, args: Value| {
            let (sent, mut answer) = ask(&mut d, id, action, args);
            assert_eq!(sent, None);
            answer.try_recv().unwrap().unwrap_err()
        };
        assert_eq!(refused("plugin:7:kitchen", "play", json!({})), "unsupported");
        assert_eq!(refused("plugin:8:kitchen", "pause", json!({})), "offline");
        assert_eq!(refused("kitchen", "pause", json!({})), "offline");
        assert_eq!(refused("plugin:7:kitchen", "pause", json!({ "x": "y".repeat(MAX_ARGS) })), "invalid");
    }

    #[test]
    fn unanswered_commands_dont_pile_up() {
        let mut d = with_kitchen(&["pause"]);
        d.register("den", "Den", "", &caps(&["pause"]));
        let mut waiting: Vec<_> = (0..MAX_PENDING).map(|_| ask(&mut d, "plugin:7:kitchen", "pause", json!({}))).collect();
        assert!(ask(&mut d, "plugin:7:kitchen", "pause", json!({})).0.is_none());
        assert!(ask(&mut d, "plugin:7:den", "pause", json!({})).0.is_some(), "another device");
        waiting.pop();
        assert!(ask(&mut d, "plugin:7:kitchen", "pause", json!({})).0.is_some(), "one gave up");
    }

    #[test]
    fn removing_a_device_ends_the_wait() {
        let mut d = with_kitchen(&["pause"]);
        let (sent, mut answer) = ask(&mut d, "plugin:7:kitchen", "pause", json!({}));
        d.remove("kitchen");
        assert_eq!(answer.try_recv(), Err(oneshot::error::TryRecvError::Closed));
        assert!(!d.result(&cmd_id(sent), true, None));
    }

    #[test]
    fn an_episode_is_looked_up_once_and_shown_as_ours() {
        let mut d = with_kitchen(&["pause"]);
        let device = d.get_mut("kitchen").unwrap();
        let at = Instant::now();
        let r = report(json!({ "type": "report", "device_id": "kitchen", "episode_id": 5, "title": "Theirs", "artwork_url": "https://evil.example",
            "position_sec": 9000, "playing": true, "speed": 400, "volume_level": 250, "sleep_timer": { "mode": "minutes", "ends_at": 100000000 } }));
        assert!(device.needs_lookup(&r, at));
        device.looked_up((5, false), Some(episode(6)), at);
        assert!(!device.needs_lookup(&r, at + Duration::from_secs(9999)));
        assert!(device.needs_lookup(&Report { is_youtube: true, ..r.clone() }, at));
        assert!(device.reported(r));
        let s = device.snapshot(1000);
        assert_eq!((s.episode_id, s.title.as_str(), s.artwork_url.as_str()), (6, "Ours", "https://x.example/a.png"));
        assert_eq!((s.position_sec, s.duration_sec, s.speed, s.volume_level, s.sleep_timer), (600.0, 600.0, 10.0, Some(100.0), None));
    }

    #[test]
    fn someone_elses_episode_shows_nothing() {
        let mut d = with_kitchen(&["pause"]);
        let device = d.get_mut("kitchen").unwrap();
        let at = Instant::now();
        device.looked_up((5, false), Some(episode(5)), at);
        device.reported(Report { episode_id: 5, playing: true, ..Default::default() });
        let foreign = Report { episode_id: 9, playing: true, volume_level: Some(30.0), ..Default::default() };
        device.looked_up((9, false), None, at);
        assert!(!device.needs_lookup(&foreign, at) && device.needs_lookup(&foreign, at + FORGET_MISSING), "asked again only after a while");
        assert!(!device.reported(foreign));
        let s = device.snapshot(0);
        assert_eq!((s.episode_id, s.playing, s.title.as_str(), s.volume_level), (0, false, "", Some(30.0)));
        assert!(device.reported(Report::default()), "idle is fine");
    }

    #[test]
    fn a_flood_runs_dry_and_recovers() {
        let start = Instant::now();
        let mut a = Allowance::new(10.0, 3.0, start);
        assert_eq!([(); 4].map(|_| a.take(start)), [true, true, true, false]);
        assert!(a.take(start + Duration::from_millis(100)));
        assert!(!a.take(start + Duration::from_millis(110)));
    }
}
