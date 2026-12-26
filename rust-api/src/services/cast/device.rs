//! One task per speaker or TV: it takes the relay's commands, plays episodes, and is the only
//! one recording their progress. A session is kept in CastSessions, so a restarted server finds
//! the device still playing and carries on.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tracing::{debug, info, warn};

use super::db::{self, Device, Kind, Session};
use super::driver::*;
use super::source::{self, Item};
use super::tracker::{Report, Tracker};
use super::{chromecast::Chromecast, upnp::Renderer, CastHub};
use crate::database::{ListenClient, ProgressWrite, TimeSaved, WriteRule};
use crate::error::AppResult;
use crate::handlers::nowplaying::{publish_speaker, withdraw_speaker, SpeakerCommand};
use crate::models::{NowPlayingSnapshot, SleepTimer};
use crate::services::episode_aliases::current_ids;
use crate::services::sync::SyncOrigin;
use crate::AppState;

/// How often a playing position goes out to the apps, like their own players do.
const PUBLISH_EVERY: Duration = Duration::from_secs(4);
/// Often enough to keep an idle device on the list (snapshots live 45 seconds).
const REFRESH_EVERY: Duration = Duration::from_secs(15);
const STATUS_TIMEOUT: Duration = Duration::from_secs(15);
/// How long a device may take from accepting an episode to playing it.
const START_TIMEOUT: Duration = Duration::from_secs(15);

/// A device that stopped while nothing was heard from it may have finished an episode with this
/// much left, not one with more.
const NEAR_END: f64 = 120.0;

/// A device that says it plays but hasn't moved for this long is waiting for data.
const WAITING: Duration = Duration::from_secs(5);

/// How many episodes that can't be played are passed over before giving up.
const PASS_OVER: usize = 5;

/// How long a device may go on reporting the place it was moved from.
const SETTLE: Duration = Duration::from_secs(3);

const ACTIONS: &[&str] =
    &["play", "pause", "stop", "seek", "skip_forward", "skip_back", "play_episode", "next", "sleep_timer", "volume_set", "volume_mute"];

pub enum Msg {
    /// Who may use the device.
    Users(Vec<i32>),
    Renamed(String),
    /// Let go of it but leave it playing, for another server process to pick up.
    Detach(oneshot::Sender<()>),
    /// Stop playing and take it off the list.
    Shutdown(oneshot::Sender<()>),
}

pub struct Handle {
    pub tx: mpsc::UnboundedSender<Msg>,
    pub device: Device,
    pub online: Arc<std::sync::atomic::AtomicBool>,
}

pub fn relay_id(device_id: i32) -> String {
    format!("cast:{device_id}")
}

struct Now {
    session: Session,
    item: Item,
    content: Content,
    play: Play,
    position: f64,
    /// When `position` was true.
    at: Instant,
    duration: f64,
    tracker: Tracker,
    paused_since: Option<Instant>,
    /// When it last got anywhere.
    advanced: Instant,
    /// The first position it reported, and when.
    first: Option<(f64, Instant)>,
    /// The positions it reports move. Some renderers always say 0:00:00.
    ticks: bool,
    /// Just moved here; the device may still report the old place for a moment.
    moved: Option<(f64, Instant)>,
    /// Carried over from before this process, or from before the device went away; nothing was
    /// heard from it since.
    restored: bool,
    /// The device didn't answer the last time.
    silent: bool,
    /// The last position recorded.
    recorded: f64,
}

impl Now {
    fn move_to(&mut self, position: f64) {
        let now = Instant::now();
        (self.position, self.at, self.advanced, self.moved) = (position, now, now, Some((position, now)));
    }

    /// The position in a report, if it can be believed.
    fn heard(&mut self, reported: Option<f64>) -> Option<f64> {
        let position = reported?;
        let (first, at) = *self.first.get_or_insert_with(|| (position, Instant::now()));
        self.ticks |= (position - first).abs() >= 0.5;
        (self.ticks || (position >= 1.0 && at.elapsed() < WAITING)).then_some(position)
    }

    /// Whether a reported position is still the one from before the last move.
    fn is_stale(&self, position: f64) -> bool {
        self.moved.is_some_and(|(to, at)| at.elapsed() < SETTLE && (position - to).abs() > SETTLE.as_secs_f64() * 2.0 + 1.0)
    }

    fn position_now(&self) -> f64 {
        let moved = if self.play == Play::Playing { self.at.elapsed().as_secs_f64() * self.session.speed } else { 0.0 };
        let position = self.position + moved;
        if self.duration > 0.0 { position.min(self.duration) } else { position }
    }
}

struct Actor {
    hub: CastHub,
    state: AppState,
    device: Device,
    driver: Option<Box<dyn Driver>>,
    commands: mpsc::UnboundedSender<SpeakerCommand>,
    allowed: Vec<i32>,
    registered: HashMap<i32, u64>,
    published: HashMap<i32, NowPlayingSnapshot>,
    published_at: Option<Instant>,
    now: Option<Now>,
    /// Handed to the device but not playing yet, with the device's session.
    loading: Option<(Content, Option<String>)>,
    /// Another app is playing on it.
    other: bool,
    online: Arc<std::sync::atomic::AtomicBool>,
    failing_since: Option<Instant>,
    volume: Option<f64>,
    muted: Option<bool>,
}

pub fn spawn(hub: CastHub, state: AppState, device: Device, users: Vec<i32>) -> Handle {
    let (tx, rx) = mpsc::unbounded_channel();
    let (commands, commands_rx) = mpsc::unbounded_channel();
    let online = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let actor = Actor {
        hub,
        state,
        device: device.clone(),
        driver: None,
        commands,
        allowed: users,
        registered: HashMap::new(),
        published: HashMap::new(),
        published_at: None,
        now: None,
        loading: None,
        other: false,
        online: online.clone(),
        failing_since: None,
        volume: None,
        muted: None,
    };
    tokio::spawn(actor.run(rx, commands_rx));
    Handle { tx, device, online }
}

fn unix_now() -> f64 {
    chrono::Utc::now().timestamp_millis() as f64 / 1000.0
}

/// What playing at `position` calls for.
#[derive(Debug, PartialEq)]
enum Step {
    Nothing,
    Skip { to: f64, ad: bool },
    /// Into the end the user skips.
    End,
}

fn step(item: &Item, position: f64, duration: f64) -> Step {
    if duration > 0.0 && item.end_skip > 0.0 && position >= duration - item.end_skip {
        return Step::End;
    }
    let ads = item.ads_fit(duration);
    match item.skips.iter().find(|s| position >= s.start && position < s.end - 1.0 && (ads || !s.ad)) {
        Some(s) if duration > 0.0 && s.end >= duration - 1.0 => Step::End,
        Some(s) => Step::Skip { to: s.end, ad: s.ad },
        None => Step::Nothing,
    }
}

/// The sleep timer after an episode ended: `None` to stop here, else what's left of it.
fn after_episode(timer: Option<SleepTimer>) -> Option<Option<SleepTimer>> {
    match timer {
        Some(SleepTimer::EndOfEpisode) => None,
        Some(SleepTimer::Episodes { left }) if left <= 1 => None,
        Some(SleepTimer::Episodes { left: 2 }) => Some(Some(SleepTimer::EndOfEpisode)),
        Some(SleepTimer::Episodes { left }) => Some(Some(SleepTimer::Episodes { left: left - 1 })),
        other => Some(other),
    }
}

fn sleep_timer(args: &Value, now: i64) -> Result<Option<SleepTimer>, &'static str> {
    let count = |key: &str, max: i64| args[key].as_i64().filter(|n| (1..=max).contains(n)).ok_or("invalid");
    match args["mode"].as_str().unwrap_or_default() {
        "off" => Ok(None),
        "minutes" => Ok(Some(SleepTimer::Minutes { ends_at: now + count("minutes", 24 * 60)? * 60 })),
        "end_of_episode" => Ok(Some(SleepTimer::EndOfEpisode)),
        "episodes" => Ok(Some(match count("episodes", 100)? {
            1 => SleepTimer::EndOfEpisode,
            n => SleepTimer::Episodes { left: n as u32 },
        })),
        _ => Err("invalid"),
    }
}

struct Next {
    episode_id: i32,
    is_youtube: bool,
    playlist_id: Option<i32>,
    /// From the queue: it becomes the queue's first episode.
    from_queue: bool,
    /// The queue after skipping to it.
    order: Vec<(i32, Option<bool>)>,
}

/// What follows an episode, in the order every app uses: the playlist it was started from, the
/// next episode of a podcast that plays on, the queue. With `skip` someone asked for it: it goes
/// on from the episode's place in the queue, and what was passed goes to the end. Nothing in
/// `passed`, the episode itself included, comes again.
async fn next_after(state: &AppState, s: &Session, podcast_id: i32, skip: bool, passed: &[(i32, bool)]) -> AppResult<Option<Next>> {
    let db = &state.db_pool;
    if let Some(playlist) = s.playlist_id {
        if let Some(e) = db.get_next_playlist_episode(s.episode_id, playlist, s.user_id).await?.filter(|e| !passed.contains(&(e.episodeid, e.is_youtube))) {
            return Ok(Some(Next { episode_id: e.episodeid, is_youtube: e.is_youtube, playlist_id: Some(playlist), from_queue: false, order: Vec::new() }));
        }
    }
    if !s.is_youtube && db.get_auto_play_next_status(podcast_id, s.user_id).await? == Some(true) {
        if let Some(e) = db.get_next_podcast_episode(s.episode_id, s.user_id).await?.filter(|e| !passed.contains(&(e.episodeid, e.is_youtube))) {
            return Ok(Some(Next { episode_id: e.episodeid, is_youtube: e.is_youtube, playlist_id: None, from_queue: false, order: Vec::new() }));
        }
    }
    if !skip && !db.get_auto_play_queue(s.user_id).await? {
        return Ok(None);
    }
    let mut queue = db.get_queued_episodes(s.user_id).await?;
    queue.sort_by_key(|e| e.queueposition.unwrap_or(i32::MAX));
    let current = queue.iter().position(|e| (e.episodeid, e.is_youtube) == (s.episode_id, s.is_youtube));
    let from = if skip { current.map_or(0, |at| at + 1) } else { 0 };
    let next = (0..queue.len()).map(|i| (from + i) % queue.len()).find(|i| !passed.contains(&(queue[*i].episodeid, queue[*i].is_youtube)) && !queue[*i].completed);
    Ok(next.map(|at| {
        let (episode_id, is_youtube) = (queue[at].episodeid, queue[at].is_youtube);
        queue.rotate_left(at);
        let order = if skip { queue.iter().map(|e| (e.episodeid, Some(e.is_youtube))).collect() } else { Vec::new() };
        Next { episode_id, is_youtube, playlist_id: None, from_queue: true, order }
    }))
}

/// Whether the user's phone or browser is playing the same episode.
async fn playing_in_an_app(state: &AppState, s: &Session) -> bool {
    let devices = state.redis_client.get_now_playing_devices(s.user_id).await.unwrap_or_default();
    devices.iter().any(|d| d.playing && (d.episode_id, d.is_youtube) == (s.episode_id, s.is_youtube) && !d.device_id.starts_with("cast:"))
}

struct Start {
    user_id: i32,
    episode_id: i32,
    is_youtube: bool,
    /// Else where the user left off.
    position: Option<f64>,
    playlist_id: Option<i32>,
    sleep: Option<SleepTimer>,
    /// Make it the queue's first episode, unless its podcast plays on by itself.
    anchor: bool,
}

impl Actor {
    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<Msg>, mut commands: mpsc::UnboundedReceiver<SpeakerCommand>) {
        if let Err(e) = self.restore().await {
            warn!("Restoring what {} was playing failed: {e}", self.device.name);
        }
        let mut due = tokio::time::Instant::now();
        loop {
            tokio::select! {
                msg = rx.recv() => match msg {
                    None => return self.detach().await,
                    Some(Msg::Users(users)) => self.set_users(users).await,
                    Some(Msg::Renamed(name)) => { self.device.name = name; self.publish(true).await }
                    Some(Msg::Detach(done)) => { self.detach().await; let _ = done.send(()); return }
                    Some(Msg::Shutdown(done)) => { self.shutdown().await; let _ = done.send(()); return }
                },
                Some(c) = commands.recv() => {
                    let result = self.command(c.user_id, &c.action, &c.args).await;
                    if let Err(e) = result {
                        debug!("{} didn't {}: {e}", self.device.name, c.action);
                    }
                    let _ = c.reply.send(result);
                    self.publish(true).await;
                    // Look again soon: most commands take the device a moment.
                    due = due.min(tokio::time::Instant::now() + Duration::from_millis(300));
                }
                _ = tokio::time::sleep_until(due) => {
                    self.tick().await;
                    let gone = self.failing_since.is_some_and(|at| at.elapsed() >= self.hub.config().offline_after);
                    let every = if self.now.is_some() && !gone { self.hub.config().poll } else { self.hub.config().idle_poll };
                    due = tokio::time::Instant::now() + every;
                }
            }
        }
    }

    // ---- the device -------------------------------------------------------------------------

    /// The connection, opened if there's none.
    async fn driver(&mut self) -> DriverResult<&mut Box<dyn Driver>> {
        if self.driver.is_none() {
            let mut driver: Box<dyn Driver> = match self.device.kind {
                Kind::Cast => Box::new(Chromecast::connect(&self.device.address).await?),
                Kind::Upnp => Box::new(Renderer::connect(&self.device.address).await?),
            };
            let ours = self.now.as_ref().map(|n| (n.content.clone(), n.session.app_session.clone())).or(self.loading.clone());
            if let Some((content, app_session)) = ours {
                driver.adopt(content, app_session);
            }
            self.driver = Some(driver);
        }
        Ok(self.driver.as_mut().unwrap())
    }

    async fn look(&mut self) -> DriverResult<Status> {
        let look = async { self.driver().await?.status().await };
        match tokio::time::timeout(STATUS_TIMEOUT, look).await {
            Ok(result) => result,
            Err(_) => Err(DriverError::Offline("timed out".into())),
        }
    }

    async fn tick(&mut self) {
        match self.look().await {
            Ok(status) => {
                self.failing_since = None;
                self.volume = status.volume;
                self.muted = status.muted;
                self.set_online(true).await;
                self.follow(status).await;
                self.publish(false).await;
            }
            Err(e) => {
                self.driver = None;
                let since = *self.failing_since.get_or_insert_with(Instant::now);
                if let Some(now) = self.now.as_mut() {
                    now.silent = true;
                }
                if since.elapsed() < self.hub.config().offline_after {
                    return self.publish(false).await;
                }
                // It may still be playing, or be back soon.
                if let Some(now) = self.now.as_mut().filter(|n| !n.restored) {
                    info!("{} went away ({e})", self.device.name);
                    // From here on there's no telling where it is.
                    (now.restored, now.play) = (true, Play::Buffering);
                    let report = now.tracker.report();
                    self.record(report, false).await;
                }
                if self.now.is_some() && since.elapsed() >= self.hub.config().release_after {
                    self.end(false).await;
                }
                self.other = false;
                self.set_online(false).await;
            }
        }
    }

    /// Act on what the device says it's doing.
    async fn follow(&mut self, status: Status) {
        let Some(now) = self.now.as_mut() else {
            self.other = status.doing == Doing::Other;
            return;
        };
        self.other = false;
        let restored = std::mem::take(&mut now.restored);
        let silent = std::mem::take(&mut now.silent);
        if let Some(d) = status.duration {
            now.duration = d;
        }
        let clock = now.position_now();
        let position = now.heard(status.position);
        let play = match status.doing {
            Doing::Ours(play) => play,
            Doing::Other => {
                info!("Another app took over {}", self.device.name);
                self.end(false).await;
                self.other = true;
                return;
            }
            Doing::Nothing => Play::Stopped,
        };
        match play {
            Play::Finished => return self.finished(!restored).await,
            Play::Stopped | Play::Failed => {
                // It may have reached the end while nothing was heard from it.
                if restored {
                    let away = unix_now() - now.session.updated_at as f64;
                    let left = now.duration - f64::from(now.session.position);
                    if now.duration > 0.0 && left <= NEAR_END && away * now.session.speed >= left - 5.0 {
                        return self.finished(false).await;
                    }
                } else if (silent || !now.ticks) && now.play == Play::Playing && now.duration > 0.0 && clock >= now.duration - 5.0 {
                    return self.finished(true).await;
                }
                return self.end(false).await;
            }
            _ => {}
        }
        now.play = play;
        if position.is_some_and(|p| now.is_stale(p)) {
            return;
        }
        // Without a position that moved before there's no telling that it doesn't now.
        if play != Play::Playing || !now.ticks || position.is_none_or(|p| (p - now.position).abs() >= 0.5) {
            now.advanced = Instant::now();
        }
        (now.position, now.at) = (position.unwrap_or(clock), Instant::now());
        let waited = now.advanced.elapsed();
        if waited >= self.hub.config().stuck_after {
            info!("{} got stuck; letting it go", self.device.name);
            return self.end(true).await;
        }
        let play = if waited >= WAITING { Play::Buffering } else { play };
        now.play = play;
        let (playing, speed) = (play == Play::Playing, now.session.speed);
        let position = now.position;
        // While it buffers there's no telling where it is.
        let report = if play == Play::Buffering {
            now.tracker.waited(unix_now());
            None
        } else {
            now.tracker.observe(unix_now(), position, playing, speed)
        };
        if playing {
            now.paused_since = None;
        } else if play == Play::Paused {
            let paused = now.paused_since.get_or_insert_with(Instant::now).elapsed();
            if paused >= self.hub.config().release_after {
                info!("{} was paused for a while; letting it go", self.device.name);
                return self.end(true).await;
            }
        }
        if let Some(report) = report {
            self.record(report, false).await;
        }
        if !playing {
            return;
        }
        let Some(now) = self.now.as_mut() else { return };
        if let Some(SleepTimer::Minutes { ends_at }) = now.session.sleep {
            if unix_now() >= ends_at as f64 {
                now.session.sleep = None;
                let _ = self.act("pause", |d| Box::pin(async move { d.pause().await })).await;
                self.save().await;
                return;
            }
        }
        match step(&now.item, position, now.duration) {
            Step::Nothing => {}
            Step::End => self.finished(true).await,
            Step::Skip { to, ad } => {
                if self.act("seek", |d| Box::pin(async move { d.seek(to).await })).await.is_ok() {
                    if let Some(now) = self.now.as_mut() {
                        now.tracker.skipped(to, ad);
                        now.move_to(to);
                    }
                }
            }
        }
    }

    /// Ask the device something; an error becomes the code the apps translate.
    async fn act<F>(&mut self, what: &str, f: F) -> Result<(), &'static str>
    where
        F: for<'a> FnOnce(&'a mut Box<dyn Driver>) -> std::pin::Pin<Box<dyn std::future::Future<Output = DriverResult<()>> + Send + 'a>>,
    {
        let result = match self.driver().await {
            Ok(driver) => f(driver).await,
            Err(e) => Err(e),
        };
        result.map_err(|e| {
            debug!("{}: {what} failed: {e}", self.device.name);
            match e {
                DriverError::Offline(_) => {
                    self.driver = None;
                    "offline"
                }
                DriverError::Refused(_) => "refused",
            }
        })
    }

    // ---- commands ---------------------------------------------------------------------------

    async fn command(&mut self, user_id: i32, action: &str, args: &Value) -> Result<(), &'static str> {
        if !self.registered.contains_key(&user_id) {
            return Err("offline");
        }
        if self.now.as_ref().is_some_and(|n| n.session.user_id != user_id) {
            return Err("in_use");
        }
        let number = |key: &str| args[key].as_f64().filter(|v| v.is_finite());
        match action {
            "play_episode" => {
                let mut episode_id = args["episode_id"].as_i64().and_then(|id| i32::try_from(id).ok()).ok_or("invalid")?;
                let is_youtube = args["is_youtube"].as_bool().unwrap_or(false);
                if !is_youtube {
                    // An app may still know it by the id it had before it was merged.
                    let merged = current_ids(&self.state.merged_episodes, &self.state.db_pool, &[episode_id]).await.unwrap_or_default();
                    episode_id = merged.get(&episode_id).copied().unwrap_or(episode_id);
                }
                let start = Start {
                    user_id,
                    episode_id,
                    is_youtube,
                    position: number("position_sec").filter(|p| *p >= 0.0),
                    playlist_id: args["playlist_id"].as_i64().and_then(|id| i32::try_from(id).ok()),
                    // The timer is the listener's, not the episode's.
                    sleep: self.now.as_ref().and_then(|n| n.session.sleep.filter(|s| !matches!(s, SleepTimer::Minutes { ends_at } if unix_now() >= *ends_at as f64))),
                    anchor: !args["playlist_id"].is_i64(),
                };
                return self.start(start).await;
            }
            "volume_set" => {
                let level = number("volume_level").ok_or("invalid")?.clamp(0.0, 100.0);
                self.act(action, move |d| Box::pin(async move { d.set_volume(level).await })).await?;
                self.volume = Some(level);
                return Ok(());
            }
            "volume_mute" => {
                let muted = args["muted"].as_bool().ok_or("invalid")?;
                self.act(action, move |d| Box::pin(async move { d.set_muted(muted).await })).await?;
                self.muted = Some(muted);
                return Ok(());
            }
            _ => {}
        }
        let now = self.now.as_mut().ok_or("nothing_playing")?;
        let seek_to = match action {
            "seek" => Some(number("position_sec").ok_or("invalid")?),
            "skip_forward" => Some(now.position_now() + number("seconds").unwrap_or(30.0)),
            "skip_back" => Some(now.position_now() - number("seconds").unwrap_or(15.0)),
            _ => None,
        };
        if let Some(to) = seek_to {
            // Not onto the very end, where some devices stop without saying they finished.
            let last = if now.duration > 0.0 { (now.duration - 1.0).max(0.0) } else { f64::MAX };
            let to = to.clamp(0.0, last);
            self.act(action, move |d| Box::pin(async move { d.seek(to).await })).await?;
            let Some(now) = self.now.as_mut() else { return Ok(()) };
            now.move_to(to);
            let playing = now.play == Play::Playing;
            if let Some(report) = now.tracker.observe(unix_now(), to, playing, now.session.speed) {
                self.record(report, false).await;
            }
            return Ok(());
        }
        match action {
            "play" => {
                self.act(action, |d| Box::pin(async move { d.play().await })).await?;
                if let Some(now) = self.now.as_mut() {
                    (now.play, now.at, now.advanced, now.paused_since) = (Play::Playing, Instant::now(), Instant::now(), None);
                    // One that ran out while it was paused has nothing left to stop.
                    if matches!(now.session.sleep, Some(SleepTimer::Minutes { ends_at }) if unix_now() >= ends_at as f64) {
                        now.session.sleep = None;
                        self.save().await;
                    }
                }
            }
            "pause" => {
                let position = now.position_now();
                self.act(action, |d| Box::pin(async move { d.pause().await })).await?;
                if let Some(now) = self.now.as_mut() {
                    (now.play, now.position, now.at) = (Play::Paused, position, Instant::now());
                }
            }
            "stop" => self.end(true).await,
            "set_speed" if self.device.kind == Kind::Cast => {
                let speed = number("speed").ok_or("invalid")?.clamp(*CAST_SPEEDS.start(), *CAST_SPEEDS.end());
                self.act(action, move |d| Box::pin(async move { d.set_speed(speed).await })).await?;
                if let Some(now) = self.now.as_mut() {
                    // What was played so far was at the old speed.
                    let (position, playing) = (now.position_now(), now.play == Play::Playing);
                    let report = now.tracker.observe(unix_now(), position, playing, now.session.speed);
                    (now.position, now.at, now.session.speed) = (position, Instant::now(), speed);
                    if let Some(report) = report {
                        self.record(report, false).await;
                    }
                    self.save().await;
                }
            }
            "sleep_timer" => {
                now.session.sleep = sleep_timer(args, unix_now() as i64)?;
                self.save().await;
            }
            "next" => {
                let (session, podcast_id) = (now.session.clone(), now.item.podcast_id);
                let sleep = session.sleep;
                let order = self.start_next(session, podcast_id, sleep, true).await?;
                if !order.is_empty() {
                    if let Err(e) = self.state.db_pool.reorder_queue(user_id, order).await {
                        warn!("Moving the skipped episode failed: {e}");
                    }
                }
            }
            _ => return Err("unsupported"),
        }
        Ok(())
    }

    // ---- sessions ---------------------------------------------------------------------------

    async fn start(&mut self, start: Start) -> Result<(), &'static str> {
        let failed = |e: crate::error::AppError| {
            warn!("Preparing an episode for a speaker failed: {e}");
            "unplayable"
        };
        let mut item = source::resolve(&self.state, start.user_id, start.episode_id, start.is_youtube, self.device.video).await.map_err(failed)??;
        if let Some(position) = start.position {
            item.resume = position;
        }
        if item.duration > 0.0 && item.resume >= item.duration - 2.0 {
            item.resume = item.start_skip;
        }
        // Where the last one was left, before this one replaces it.
        if let Some(now) = self.now.as_mut() {
            let report = now.tracker.report();
            self.record(report, false).await;
        }
        let server = self.server_address().await;
        let speed = if self.device.kind == Kind::Cast { item.speed.clamp(*CAST_SPEEDS.start(), *CAST_SPEEDS.end()) } else { 1.0 };
        let mut result = self.load(&start, &item, server.as_deref(), speed).await;
        if result == Err("unplayable") && item.public && self.device.kind == Kind::Cast && server.is_some() {
            // The device couldn't fetch it itself; perhaps this server can.
            item.public = false;
            result = self.load(&start, &item, server.as_deref(), speed).await;
        }
        if let Err(code) = result {
            info!("{} couldn't play episode {}: {code}", self.device.name, item.episode_id);
            self.now = None;
            let _ = db::delete_session(&self.state.db_pool, self.device.id).await;
            if let Some(d) = self.driver.as_mut() {
                let _ = d.stop().await;
            }
            return Err(code);
        }
        // Started somewhere else than where the user left off: that's their place now.
        if let Some(now) = self.now.as_mut() {
            let report = now.tracker.report();
            self.record(report, false).await;
        }
        let db = &self.state.db_pool;
        let follow_up = async {
            db.increment_played(start.user_id).await?;
            let plays_on = !start.is_youtube && db.get_auto_play_next_status(item.podcast_id, start.user_id).await? == Some(true);
            if start.anchor && !plays_on {
                db.move_queue_episode_to_top(start.episode_id, start.user_id, start.is_youtube).await?;
            }
            AppResult::Ok(())
        };
        if let Err(e) = follow_up.await {
            warn!("Updating the queue for a speaker failed: {e}");
        }
        Ok(())
    }

    /// Start what follows the episode of `session`, passing over what can't be played. Returns
    /// the queue as it is after a skip.
    async fn start_next(&mut self, mut session: Session, mut podcast_id: i32, sleep: Option<SleepTimer>, skip: bool) -> Result<Vec<(i32, Option<bool>)>, &'static str> {
        let user_id = session.user_id;
        let mut passed = vec![(session.episode_id, session.is_youtube)];
        let mut failure = "nothing_next";
        while passed.len() <= PASS_OVER {
            let next = next_after(&self.state, &session, podcast_id, skip, &passed).await.unwrap_or_else(|e| {
                warn!("Finding the next episode failed: {e}");
                None
            });
            let Some(next) = next else { break };
            let start = Start {
                user_id,
                episode_id: next.episode_id,
                is_youtube: next.is_youtube,
                position: None,
                playlist_id: next.playlist_id,
                sleep,
                anchor: next.from_queue,
            };
            match self.start(start).await {
                Ok(()) => return Ok(next.order),
                // The episode's fault, not the device's or the server's.
                Err(code @ ("unplayable" | "not_found" | "not_downloaded")) => failure = code,
                Err(code) => return Err(code),
            }
            passed.push((next.episode_id, next.is_youtube));
            (session.episode_id, session.is_youtube, session.playlist_id) = (next.episode_id, next.is_youtube, next.playlist_id);
            podcast_id = self.state.db_pool.get_podcast_id_from_episode(next.episode_id, user_id, next.is_youtube).await.ok().flatten().unwrap_or(0);
        }
        Err(failure)
    }

    /// Hand the device an episode and wait until it plays.
    async fn load(&mut self, start: &Start, item: &Item, server: Option<&str>, speed: f64) -> Result<(), &'static str> {
        let key = hex::encode(rand::random::<[u8; 32]>());
        let url = item.address(self.device.kind, server, &key)?;
        let through_us = url.ends_with(&key);
        let content = Content { url, token_hash: hash_key(&key) };
        let mut session = Session {
            device_id: self.device.id,
            user_id: start.user_id,
            episode_id: item.episode_id,
            is_youtube: item.is_youtube,
            playlist_id: start.playlist_id,
            token_hash: content.token_hash.clone(),
            sound_only: item.sound_only,
            app_session: None,
            position: item.resume as i32,
            duration: item.duration as i32,
            speed,
            sleep: start.sleep,
            updated_at: unix_now() as i64,
        };
        // First, as the device asks for the link right away.
        db::save_session(&self.state.db_pool, &session).await.map_err(|e| {
            warn!("Saving a speaker's session failed: {e}");
            "unplayable"
        })?;
        self.now = None;
        let media = Media {
            content: content.clone(),
            content_type: item.content_type.to_string(),
            title: item.title.clone(),
            subtitle: item.podcast.clone(),
            artwork: item.art_for_device(server),
            video: item.video,
            duration: item.duration,
            position: item.resume,
            speed,
        };
        let (hub, state, hash) = (self.hub.clone(), self.state.clone(), content.token_hash.clone());
        let refused = async move || if through_us && !hub.was_fetched(&state, &hash).await { "cannot_reach_server" } else { "unplayable" };
        match self.act("play_episode", move |d| Box::pin(async move { d.load(&media).await })).await {
            Ok(()) => {}
            Err("refused") => return Err(refused().await),
            Err(code) => return Err(code),
        }
        self.loading = Some((content.clone(), self.driver.as_ref().and_then(|d| d.app_session())));
        let started = self.await_start(through_us.then_some(content.token_hash.as_str())).await;
        self.loading = None;
        let status = match started {
            Ok(status) => status,
            Err("unplayable") => return Err(refused().await),
            Err(code) => return Err(code),
        };
        session.app_session = self.driver.as_ref().and_then(|d| d.app_session());
        let position = status.position.filter(|p| *p > 0.0).unwrap_or(item.resume);
        let playing = status.doing == Doing::Ours(Play::Playing);
        info!("Playing episode {} on {}", item.episode_id, self.device.name);
        self.now = Some(Now {
            session,
            item: item.clone(),
            content,
            play: if playing { Play::Playing } else { Play::Paused },
            position,
            at: Instant::now(),
            duration: status.duration.unwrap_or(item.duration),
            tracker: Tracker::new(position, playing, unix_now()),
            paused_since: None,
            advanced: Instant::now(),
            first: None,
            ticks: self.device.kind == Kind::Cast,
            moved: None,
            restored: false,
            silent: false,
            recorded: item.left_off,
        });
        self.other = false;
        self.save().await;
        Ok(())
    }

    /// Wait until the device plays what it was given. Some say so before they have any of it, so
    /// one that plays from this server must have asked for the link with the key hashed as `link`.
    async fn await_start(&mut self, link: Option<&str>) -> Result<Status, &'static str> {
        let deadline = Instant::now() + START_TIMEOUT;
        loop {
            match self.look().await {
                Ok(s) => match s.doing {
                    Doing::Ours(Play::Playing | Play::Paused) => {
                        let fetched = match link {
                            Some(hash) => self.hub.was_fetched(&self.state, hash).await,
                            None => true,
                        };
                        if fetched {
                            return Ok(s);
                        }
                        if Instant::now() > deadline {
                            return Err("unplayable");
                        }
                    }
                    Doing::Ours(Play::Buffering) if Instant::now() < deadline => {}
                    _ => return Err("unplayable"),
                },
                Err(_) if Instant::now() < deadline => self.driver = None,
                Err(_) => return Err("offline"),
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }

    async fn server_address(&mut self) -> Option<String> {
        let settings = db::settings(&self.state.db_pool).await.unwrap_or_default();
        let device = super::device_ip(&self.device.address).await?;
        source::server_address(settings.server_url.as_deref(), self.hub.config().server_port, device).await
    }

    /// Pick up what the device was playing when the last process stopped.
    async fn restore(&mut self) -> AppResult<()> {
        let db = &self.state.db_pool;
        let Some(session) = db::session(db, self.device.id).await? else { return Ok(()) };
        let item = match source::resolve(&self.state, session.user_id, session.episode_id, session.is_youtube, self.device.video).await? {
            Ok(item) if self.allowed.contains(&session.user_id) => item,
            _ => return db::delete_session(db, self.device.id).await,
        };
        let url = match &item.origin {
            source::Origin::Remote { url, .. } if item.public && self.device.kind == Kind::Cast => url.clone(),
            _ => String::new(),
        };
        let position = f64::from(session.position);
        self.now = Some(Now {
            content: Content { url, token_hash: session.token_hash.clone() },
            play: Play::Buffering,
            position,
            at: Instant::now(),
            duration: f64::from(session.duration),
            tracker: Tracker::new(position, true, session.updated_at as f64),
            paused_since: None,
            advanced: Instant::now(),
            first: None,
            ticks: self.device.kind == Kind::Cast,
            moved: None,
            restored: true,
            silent: false,
            recorded: position,
            session,
            item,
        });
        Ok(())
    }

    /// The episode played to its end.
    async fn finished(&mut self, go_on: bool) {
        let Some(now) = self.now.as_mut() else { return };
        let mut report = now.tracker.report();
        report.position = if now.duration > 0.0 { now.duration } else { now.position };
        self.record(report, true).await;
        let Some(now) = self.now.as_ref() else { return };
        let (session, podcast_id) = (now.session.clone(), now.item.podcast_id);
        let Some(sleep) = after_episode(session.sleep).filter(|_| go_on) else { return self.release(true).await };
        // Nothing of the finished one is left to record.
        self.now = None;
        if self.start_next(session, podcast_id, sleep, false).await.is_err() {
            self.release(true).await;
        }
    }

    /// Record where the episode was left and forget it.
    async fn end(&mut self, stop: bool) {
        if let Some(now) = self.now.as_mut() {
            let position = now.position_now();
            let last = (now.play == Play::Playing && stop).then(|| now.tracker.observe(unix_now(), position, false, now.session.speed)).flatten();
            let report = last.unwrap_or_else(|| now.tracker.report());
            self.record(report, false).await;
        }
        self.release(stop).await;
    }

    async fn release(&mut self, stop: bool) {
        self.now = None;
        if let Err(e) = db::delete_session(&self.state.db_pool, self.device.id).await {
            warn!("Ending a speaker's session failed: {e}");
        }
        match self.driver.as_mut() {
            Some(d) if stop => {
                if let Err(e) = d.stop().await {
                    debug!("{}: stop failed: {e}", self.device.name);
                }
            }
            // Someone else has it, or it's gone: forget it without touching it.
            _ => self.driver = None,
        }
    }

    async fn record(&mut self, r: Report, finished: bool) {
        let Some(now) = self.now.as_mut() else { return };
        // Nothing happened here since the last time, but the user may have listened elsewhere.
        let played = r.listened + r.silence_skipped + r.ads_skipped >= 0.5;
        if !finished && !played && (r.position - now.recorded).abs() < 1.0 {
            return;
        }
        // An app that plays it too has the listener's place; both writing would throw it about.
        let theirs = playing_in_an_app(&self.state, &now.session).await;
        let finished = finished && !theirs;
        if !theirs {
            now.recorded = r.position;
        }
        let write = ProgressWrite {
            listened: r.listened.round() as i32,
            finished,
            duration: (now.duration >= 1.0).then_some(now.duration.round() as i32),
            client: ListenClient::Speaker,
            saved: TimeSaved { speed: r.speed_saved.round() as i32, silence: r.silence_skipped.round() as i32, ads: r.ads_skipped.round() as i32 },
            ..ProgressWrite::now(now.session.episode_id, now.session.is_youtube, r.position.max(0.0) as i32, if theirs { WriteRule::ListenOnly } else { WriteRule::Newest })
        };
        now.session.position = r.position.max(0.0) as i32;
        let (user_id, listened) = (now.session.user_id, write.listened);
        let db = &self.state.db_pool;
        let result = async {
            if db.write_progress(user_id, write, SyncOrigin::Pinepods).await?.is_some() {
                db.add_listen_seconds(user_id, listened).await?;
            }
            AppResult::Ok(())
        };
        if let Err(e) = result.await {
            warn!("Recording progress for a speaker failed: {e}");
        }
        self.save().await;
    }

    async fn save(&mut self) {
        let Some(now) = self.now.as_mut() else { return };
        now.session.duration = now.duration as i32;
        now.session.updated_at = unix_now() as i64;
        if let Err(e) = db::update_session(&self.state.db_pool, &now.session).await {
            warn!("Saving a speaker's session failed: {e}");
        }
    }

    // ---- the relay --------------------------------------------------------------------------

    async fn set_users(&mut self, users: Vec<i32>) {
        if self.now.as_ref().is_some_and(|n| !users.contains(&n.session.user_id)) {
            self.end(true).await;
        }
        self.allowed = users;
        if self.online.load(std::sync::atomic::Ordering::Relaxed) {
            self.register().await;
        }
        self.publish(false).await;
    }

    async fn set_online(&mut self, online: bool) {
        let was = self.online.swap(online, std::sync::atomic::Ordering::Relaxed);
        if online && !was {
            debug!("{} is there", self.device.name);
            self.register().await;
        } else if !online && was {
            debug!("{} is gone", self.device.name);
            self.unregister(|_| true).await;
        }
    }

    async fn register(&mut self) {
        let id = relay_id(self.device.id);
        for user in self.allowed.clone() {
            if !self.registered.contains_key(&user) {
                let conn = self.state.now_playing_manager.add_speaker(user, id.clone(), self.commands.clone()).await;
                self.registered.insert(user, conn);
            }
        }
        let allowed = self.allowed.clone();
        self.unregister(|u| !allowed.contains(&u)).await;
    }

    async fn unregister(&mut self, which: impl Fn(i32) -> bool) {
        let id = relay_id(self.device.id);
        let gone: Vec<(i32, u64)> = self.registered.iter().filter(|(u, _)| which(**u)).map(|(u, c)| (*u, *c)).collect();
        for (user, conn) in gone {
            self.registered.remove(&user);
            self.published.remove(&user);
            if self.state.now_playing_manager.remove_speaker(user, &id, conn).await {
                withdraw_speaker(&self.state, user, &id).await;
            }
        }
    }

    /// The device as one user sees it.
    fn snapshot(&self, user: i32) -> NowPlayingSnapshot {
        let mut s = NowPlayingSnapshot {
            device_id: relay_id(self.device.id),
            device_name: self.device.name.clone(),
            device_type: if self.device.video { "TV".into() } else { "Speaker".into() },
            speed: 1.0,
            in_use: self.other,
            ..Default::default()
        };
        match &self.now {
            Some(now) if now.session.user_id != user => {
                // Not empty: apps take that for "everything".
                s.capabilities = vec!["none".into()];
                s.in_use = true;
                return s;
            }
            Some(now) => {
                s.episode_id = now.session.episode_id;
                s.is_youtube = now.session.is_youtube;
                s.title = now.item.title.clone();
                s.artwork_url = now.item.artwork.clone();
                s.position_sec = now.position_now();
                s.duration_sec = now.duration;
                s.playing = matches!(now.play, Play::Playing | Play::Buffering);
                s.speed = now.session.speed;
                s.sleep_timer = now.session.sleep;
            }
            None => {}
        }
        s.capabilities = ACTIONS.iter().map(|a| a.to_string()).collect();
        if self.device.kind == Kind::Cast {
            s.capabilities.push("set_speed".into());
        }
        if self.volume.is_none() {
            s.capabilities.retain(|c| !c.starts_with("volume_"));
        }
        s.volume_level = self.volume;
        s.volume_muted = self.muted;
        s
    }

    /// Tell the apps what changed, and the position now and then.
    async fn publish(&mut self, now: bool) {
        let every = if self.now.as_ref().is_some_and(|n| n.play == Play::Playing) { PUBLISH_EVERY } else { REFRESH_EVERY };
        let due = now || self.published_at.is_none_or(|at| at.elapsed() >= every);
        for user in self.registered.keys().copied().collect::<Vec<_>>() {
            let snapshot = self.snapshot(user);
            let still = NowPlayingSnapshot { position_sec: 0.0, ..snapshot.clone() };
            if due || self.published.get(&user) != Some(&still) {
                publish_speaker(&self.state, user, snapshot).await;
                self.published.insert(user, still);
            }
        }
        if due {
            self.published_at = Some(Instant::now());
        }
    }

    async fn detach(&mut self) {
        if let Some(now) = self.now.as_mut() {
            let report = now.tracker.report();
            self.record(report, false).await;
        }
        self.unregister(|_| true).await;
    }

    async fn shutdown(&mut self) {
        if self.now.is_some() {
            self.end(true).await;
        }
        self.unregister(|_| true).await;
    }
}

#[cfg(test)]
mod tests {
    use super::super::source::{Origin, Skip};
    use super::*;
    use serde_json::json;

    fn item() -> Item {
        Item {
            episode_id: 1,
            is_youtube: false,
            podcast_id: 1,
            title: String::new(),
            podcast: String::new(),
            artwork: String::new(),
            device_artwork: None,
            duration: 600.0,
            left_off: 0.0,
            resume: 0.0,
            start_skip: 0.0,
            end_skip: 30.0,
            speed: 1.0,
            video: false,
            sound_only: false,
            origin: Origin::File("/x".into()),
            public: false,
            content_type: "audio/mpeg",
            skips: vec![Skip { start: 10.0, end: 40.0, ad: true }, Skip { start: 100.0, end: 105.0, ad: false }],
            ads_from_length: Some(600.0),
        }
    }

    #[test]
    fn parts_are_skipped_and_ads_only_in_the_copy_they_were_found_in() {
        let i = item();
        assert_eq!(step(&i, 5.0, 600.0), Step::Nothing);
        assert_eq!(step(&i, 10.0, 600.0), Step::Skip { to: 40.0, ad: true });
        assert_eq!(step(&i, 10.0, 640.0), Step::Nothing, "another copy");
        assert_eq!(step(&i, 101.0, 640.0), Step::Skip { to: 105.0, ad: false });
        assert_eq!(step(&i, 39.5, 600.0), Step::Nothing, "whole-second positions must not skip twice");
        assert_eq!(step(&i, 571.0, 600.0), Step::End);
        assert_eq!(step(&i, 571.0, 0.0), Step::Nothing, "unknown length");
    }

    #[test]
    fn sleep_timers_count_down() {
        assert_eq!(after_episode(None), Some(None));
        assert_eq!(after_episode(Some(SleepTimer::EndOfEpisode)), None);
        assert_eq!(after_episode(Some(SleepTimer::Episodes { left: 3 })), Some(Some(SleepTimer::Episodes { left: 2 })));
        assert_eq!(after_episode(Some(SleepTimer::Episodes { left: 2 })), Some(Some(SleepTimer::EndOfEpisode)));
        assert_eq!(sleep_timer(&json!({ "mode": "minutes", "minutes": 5 }), 100), Ok(Some(SleepTimer::Minutes { ends_at: 400 })));
        assert_eq!(sleep_timer(&json!({ "mode": "episodes", "episodes": 1 }), 0), Ok(Some(SleepTimer::EndOfEpisode)));
        assert_eq!(sleep_timer(&json!({ "mode": "off" }), 0), Ok(None));
        assert!(sleep_timer(&json!({ "mode": "minutes", "minutes": 0 }), 0).is_err());
    }
}
