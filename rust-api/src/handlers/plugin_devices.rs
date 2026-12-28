//! A plugin's connection: the devices it brings, such as every speaker of a Music Assistant
//! server, and the actions its user has it do.
//!
//! One socket at `/ws/api/plugin/connect` registers many devices. Each becomes a speaker on the
//! now-playing relay ([`super::nowplaying`]), so the user's apps list and control it like one
//! this server runs itself. The user is the token's; nothing in the request names one.
//! [`crate::services::plugin_devices`] has the messages and what is made of them.
//!
//! A plugin has one connection. A newer one closes the older, also on another replica: who holds
//! a plugin's devices is kept in Valkey, and only the holder shows them or takes them off.
//!
//! Close codes: [`CLOSE_REPLACED`], [`CLOSE_REVOKED`], [`CLOSE_TOO_FAST`], [`CLOSE_TOO_SLOW`],
//! [`CLOSE_TOO_MANY_DEVICES`], 1001 when the server stops and 1009 for a message over the size
//! limit.

use std::collections::{BTreeSet, HashMap};
use std::ops::ControlFlow;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::{
    extract::{
        ws::{close_code, rejection::WebSocketUpgradeRejection, CloseFrame, Message, WebSocket, WebSocketUpgrade},
        State,
    },
    http::HeaderMap,
    response::{IntoResponse, Response},
};
use futures::{sink::SinkExt, stream::{SplitSink, SplitStream, StreamExt}};
use tokio::sync::{mpsc, oneshot, watch, Notify};
use tokio::time::{timeout, MissedTickBehavior};

use super::nowplaying::{announce_plugin, ask_plugin_elsewhere, tell_settings_changed, update_speakers, SpeakerCommand, CLOSE_REPLACED, IDLE_TIMEOUT, PING_INTERVAL};
use crate::{
    error::{AppError, AppResult},
    services::{
        cast::driver::clean_text,
        episode_aliases::current_ids,
        plugin_devices::{relay_prefix, Actions, Allowance, Devices, Episode, Outcome, PluginMsg, Problem, Registration, Report, ServerMsg, MAX_FRAME},
        plugins::{self, subject::Subject, PluginCaller, Scope},
    },
    AppState,
};

/// The token was revoked, its user deleted, or plugins were turned off.
pub const CLOSE_REVOKED: u16 = 4001;
/// Too many messages.
pub const CLOSE_TOO_FAST: u16 = 4002;
/// The plugin doesn't read what it's sent.
pub const CLOSE_TOO_SLOW: u16 = 4003;
pub const CLOSE_TOO_MANY_DEVICES: u16 = 4004;

/// Messages a second, and how many at once.
const RATE: f64 = 50.0;
const BURST: f64 = 300.0;
/// Messages waiting to be sent to the plugin.
const BACKLOG: usize = 512;
/// Often enough that snapshots (45 seconds) never run out.
const KEEP_EVERY: Duration = Duration::from_secs(15);
/// Reports of many devices go out to the apps together.
const PUBLISH_EVERY: Duration = Duration::from_millis(250);
/// How long a claim outlives its connection.
const CLAIM_SECONDS: u64 = 120;
/// How long to wait for the other side when closing.
const GOODBYE: Duration = Duration::from_secs(2);

/// Why a connection ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Gone,
    Replaced,
    Revoked,
    Stopping,
    TooFast,
    TooSlow,
    TooLarge,
    TooManyDevices,
}

impl End {
    fn frame(self) -> Option<CloseFrame> {
        let (code, reason) = match self {
            End::Gone => return None,
            End::Replaced => (CLOSE_REPLACED, "replaced by a newer connection of this plugin"),
            End::Revoked => (CLOSE_REVOKED, "this plugin may no longer connect"),
            End::Stopping => (close_code::AWAY, "the server is stopping"),
            End::TooFast => (CLOSE_TOO_FAST, "too many messages"),
            End::TooSlow => (CLOSE_TOO_SLOW, "messages are not being read"),
            End::TooLarge => (close_code::SIZE, "message too large"),
            End::TooManyDevices => (CLOSE_TOO_MANY_DEVICES, "too many devices"),
        };
        Some(CloseFrame { code, reason: reason.into() })
    }
}

// ============================ One connection per plugin ============================

/// What the server wants from a connected plugin.
pub enum Ask {
    /// Its settings changed.
    SettingsChanged,
    /// Do an action. Dropping `reply` means it's offline.
    Action { action: String, target: Subject, reply: oneshot::Sender<Outcome> },
}

struct Live {
    connection: String,
    asks: mpsc::UnboundedSender<Ask>,
    replaced: Arc<Notify>,
    recheck: Arc<Notify>,
    /// Closes when the connection has let go of its devices.
    gone: watch::Receiver<()>,
}

/// The plugins connected to this instance.
#[derive(Default)]
pub struct PluginConnections(Mutex<HashMap<i32, Live>>);

/// A connection's place in [`PluginConnections`].
struct Place {
    connection: String,
    asks: mpsc::UnboundedReceiver<Ask>,
    replaced: Arc<Notify>,
    recheck: Arc<Notify>,
    _held: watch::Sender<()>,
}

impl PluginConnections {
    /// Take the plugin's place, once the connection that has it let go.
    async fn enter(&self, plugin_id: i32) -> Place {
        let (held, gone) = watch::channel(());
        let connection = uuid::Uuid::new_v4().to_string();
        let (asks, asked) = mpsc::unbounded_channel();
        let place = Place { connection: connection.clone(), asks: asked, replaced: Default::default(), recheck: Default::default(), _held: held };
        let live = Live { connection, asks, replaced: place.replaced.clone(), recheck: place.recheck.clone(), gone };
        let previous = self.0.lock().unwrap().insert(plugin_id, live);
        if let Some(mut previous) = previous {
            previous.replaced.notify_one();
            let _ = timeout(GOODBYE, async { while previous.gone.changed().await.is_ok() {} }).await;
        }
        place
    }

    /// Hand something to the plugin's connection here. False if it has none.
    pub fn ask(&self, plugin_id: i32, ask: Ask) -> bool {
        self.0.lock().unwrap().get(&plugin_id).is_some_and(|live| live.asks.send(ask).is_ok())
    }

    fn leave(&self, plugin_id: i32, place: Place) {
        let mut live = self.0.lock().unwrap();
        if live.get(&plugin_id).is_some_and(|l| l.connection == place.connection) {
            live.remove(&plugin_id);
        }
    }

    /// Have the plugin's connection here, if any, see whether it's still the newest.
    pub fn recheck(&self, plugin_id: i32) {
        if let Some(live) = self.0.lock().unwrap().get(&plugin_id) {
            live.recheck.notify_one();
        }
    }
}

// ============================ Asking a plugin ============================

/// How long a plugin has for an action.
pub const ACTION_WITHIN: Duration = Duration::from_secs(20);

/// Where Valkey keeps which connection is the plugin's.
fn claim(plugin_id: i32) -> String {
    format!("plugin:{plugin_id}:connection")
}

/// Whether the plugin has a connection, here or on another replica.
pub async fn is_connected(state: &AppState, plugin_id: i32) -> bool {
    let here = state.now_playing_manager.plugins.0.lock().unwrap().contains_key(&plugin_id);
    here || (state.redis_client.is_shared() && state.redis_client.exists(&claim(plugin_id)).await.unwrap_or(false))
}

/// Have the plugin do an action, if it's connected here. `None` if it isn't.
pub async fn act_here(state: &AppState, plugin_id: i32, action: String, target: Subject) -> Option<Outcome> {
    let (reply, outcome) = oneshot::channel();
    if !state.now_playing_manager.plugins.ask(plugin_id, Ask::Action { action, target, reply }) {
        return None;
    }
    Some(match timeout(ACTION_WITHIN, outcome).await {
        Ok(outcome) => outcome.unwrap_or(Outcome::Offline),
        Err(_) => Outcome::Timeout,
    })
}

/// Have the plugin do an action, wherever it's connected.
pub async fn act(state: &AppState, plugin_id: i32, action: &str, target: Subject) -> Outcome {
    if let Some(outcome) = act_here(state, plugin_id, action.to_string(), target.clone()).await {
        return outcome;
    }
    if !is_connected(state, plugin_id).await {
        return Outcome::Offline;
    }
    ask_plugin_elsewhere(state, plugin_id, action, target).await
}

/// Tell the plugin, wherever it's connected, to fetch its settings again.
pub async fn settings_changed(state: &AppState, plugin_id: i32) {
    if !state.now_playing_manager.plugins.ask(plugin_id, Ask::SettingsChanged) {
        tell_settings_changed(state, plugin_id).await;
    }
}

// ============================ The socket ============================

/// `/ws/api/plugin/connect`, with the plugin's token in the `Authorization` header.
pub async fn plugin_websocket(
    State(state): State<AppState>,
    headers: HeaderMap,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    let (caller, scopes) = match plugins::identify(&state, &headers).await {
        Ok((_, scopes)) if !scopes.iter().any(|s| matches!(s, Scope::Devices | Scope::Interface)) => {
            return AppError::forbidden("This plugin has neither the \"devices\" nor the \"interface\" scope").into_response();
        }
        Ok(caller) => caller,
        Err(e) => return e.into_response(),
    };
    let brings_devices = scopes.contains(&Scope::Devices);
    match ws {
        Ok(ws) => ws.max_message_size(MAX_FRAME).max_frame_size(MAX_FRAME).on_upgrade(move |socket| handle_socket(socket, caller, brings_devices, state)),
        Err(e) => e.into_response(),
    }
}

async fn handle_socket(socket: WebSocket, caller: PluginCaller, brings_devices: bool, state: AppState) {
    let Some(_open) = state.plugins.hold() else { return };
    let mut place = state.now_playing_manager.plugins.enter(caller.plugin_id).await;
    let (sink, mut stream) = socket.split();
    let (out, queued) = mpsc::channel(BACKLOG);
    let (goodbye, last) = oneshot::channel();
    let mut writer = tokio::spawn(write(sink, queued, last));
    let (commands, commands_rx) = mpsc::unbounded_channel();

    tracing::info!("Plugin {} connected for user {}", caller.plugin_id, caller.user_id);
    let mut connection = Connection {
        devices: Devices::new(caller.plugin_id),
        state: state.clone(),
        brings_devices,
        actions: Actions::default(),
        claim: claim(caller.plugin_id),
        id: place.connection.clone(),
        changed: BTreeSet::new(),
        caller: caller.clone(),
        out,
        commands,
    };
    let end = tokio::select! {
        biased;
        _ = plugins::until_revoked(&state, &caller) => End::Revoked,
        _ = state.plugins.stopped() => End::Stopping,
        _ = place.replaced.notified() => End::Replaced,
        end = connection.serve(&mut stream, commands_rx, &mut place.asks, &place.recheck) => end,
    };

    // The devices go first: closing depends on the other side.
    connection.let_go(end).await;
    state.now_playing_manager.plugins.leave(caller.plugin_id, place);
    tracing::info!("Plugin {} disconnected: {end:?}", caller.plugin_id);
    if let Some(frame) = end.frame() {
        let _ = goodbye.send(frame);
        let _ = timeout(GOODBYE, &mut writer).await;
        // Until it hung up too, or what it still sends could cost it the reason.
        let _ = timeout(GOODBYE, async { while let Some(Ok(_)) = stream.next().await {} }).await;
    }
    writer.abort();
}

async fn write(mut sink: SplitSink<WebSocket, Message>, mut queued: mpsc::Receiver<Message>, mut last: oneshot::Receiver<CloseFrame>) {
    loop {
        let message = tokio::select! {
            biased;
            frame = &mut last => match frame {
                Ok(frame) => Message::Close(Some(frame)),
                Err(_) => return,
            },
            Some(message) = queued.recv() => message,
        };
        let closing = matches!(message, Message::Close(_));
        if sink.send(message).await.is_err() || closing {
            return;
        }
    }
}

struct Connection {
    state: AppState,
    caller: PluginCaller,
    /// Where Valkey keeps which connection holds the plugin's devices.
    claim: String,
    id: String,
    /// It may register devices.
    brings_devices: bool,
    devices: Devices,
    actions: Actions,
    /// Devices the apps have to hear about.
    changed: BTreeSet<String>,
    out: mpsc::Sender<Message>,
    commands: mpsc::UnboundedSender<SpeakerCommand>,
}

type Flow = ControlFlow<End>;

impl Connection {
    async fn serve(
        &mut self,
        stream: &mut SplitStream<WebSocket>,
        mut commands: mpsc::UnboundedReceiver<SpeakerCommand>,
        asks: &mut mpsc::UnboundedReceiver<Ask>,
        recheck: &Notify,
    ) -> End {
        self.take_over().await;
        if let ControlFlow::Break(end) = self.send(ServerMsg::ready()) {
            return end;
        }
        let mut allowance = Allowance::new(RATE, BURST, Instant::now());
        let mut heard = Instant::now();
        let mut ping = tokio::time::interval(PING_INTERVAL);
        let mut keep = tokio::time::interval(KEEP_EVERY);
        for ticker in [&mut ping, &mut keep] {
            ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
            ticker.reset();
        }
        let mut publish_at = tokio::time::Instant::now();
        let out = self.out.clone();
        loop {
            let flow = tokio::select! {
                frame = stream.next() => {
                    heard = Instant::now();
                    match frame {
                        _ if !allowance.take(heard) => Flow::Break(End::TooFast),
                        Some(Ok(Message::Text(text))) => self.message(text.as_str()).await,
                        Some(Ok(Message::Binary(_))) => self.send(Problem::InvalidMessage.about(None)),
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => Flow::Continue(()),
                        Some(Err(e)) if e.to_string().contains("too long") => Flow::Break(End::TooLarge),
                        Some(Ok(Message::Close(_)) | Err(_)) | None => Flow::Break(End::Gone),
                    }
                }
                Some(command) = commands.recv() => match self.devices.command(command) {
                    Some(msg) => self.send(msg),
                    None => Flow::Continue(()),
                },
                Some(ask) = asks.recv() => {
                    let msg = match ask {
                        Ask::SettingsChanged => Some(ServerMsg::SettingsChanged),
                        Ask::Action { action, target, reply } => self.actions.ask(action, target, reply),
                    };
                    msg.map_or(Flow::Continue(()), |msg| self.send(msg))
                }
                _ = tokio::time::sleep_until(publish_at), if !self.changed.is_empty() => {
                    let flow = self.publish().await;
                    publish_at = tokio::time::Instant::now() + PUBLISH_EVERY;
                    flow
                }
                _ = recheck.notified() => self.still_ours().await,
                _ = keep.tick() => self.keep().await,
                _ = ping.tick() => {
                    if heard.elapsed() > IDLE_TIMEOUT {
                        Flow::Break(End::Gone)
                    } else {
                        self.queue(Message::Ping(Vec::new().into()))
                    }
                }
                _ = out.closed() => Flow::Break(End::Gone),
            };
            if let ControlFlow::Break(end) = flow {
                return end;
            }
        }
    }

    // ---- to the plugin ----------------------------------------------------------------------

    fn queue(&self, message: Message) -> Flow {
        match self.out.try_send(message) {
            Ok(()) => Flow::Continue(()),
            Err(mpsc::error::TrySendError::Full(_)) => Flow::Break(End::TooSlow),
            Err(mpsc::error::TrySendError::Closed(_)) => Flow::Break(End::Gone),
        }
    }

    fn send(&self, msg: ServerMsg) -> Flow {
        self.queue(Message::Text(serde_json::to_string(&msg).unwrap_or_default().into()))
    }

    // ---- from the plugin --------------------------------------------------------------------

    async fn message(&mut self, text: &str) -> Flow {
        match serde_json::from_str(text) {
            Ok(PluginMsg::Register { .. } | PluginMsg::Unregister { .. } | PluginMsg::Report(_)) if !self.brings_devices => {
                self.send(Problem::MissingScope.about(None))
            }
            Ok(PluginMsg::Register { device_id, name, device_type, capabilities, controls }) => {
                match self.devices.register(&device_id, &name, &device_type, &capabilities, controls.as_ref()) {
                    Registration::TooMany => return Flow::Break(End::TooManyDevices),
                    Registration::Invalid => return self.send(Problem::InvalidDevice.about(None)),
                    Registration::InvalidControls(why) => {
                        return self.send(ServerMsg::Error { code: Problem::InvalidControls, device_id: Some(device_id), detail: why.into() });
                    }
                    Registration::Changed => {}
                    Registration::New => {
                        if let Some(device) = self.devices.get_mut(&device_id) {
                            let manager = &self.state.now_playing_manager;
                            device.conn_id = manager.add_speaker(self.caller.user_id, device.relay_id.clone(), self.commands.clone()).await;
                        }
                    }
                }
                let registered = self.devices.registered(&device_id);
                self.changed.insert(device_id);
                registered.map_or(Flow::Continue(()), |msg| self.send(msg))
            }
            Ok(PluginMsg::Unregister { device_id }) => {
                self.changed.remove(&device_id);
                let Some(device) = self.devices.remove(&device_id) else { return self.send(Problem::UnknownDevice.about(Some(&device_id))) };
                if self.state.now_playing_manager.remove_speaker(self.caller.user_id, &device.relay_id, device.conn_id).await {
                    update_speakers(&self.state, self.caller.user_id, Vec::new(), &[device.relay_id]).await;
                }
                Flow::Continue(())
            }
            Ok(PluginMsg::Report(report)) => match self.report(report).await {
                Some(problem) => self.send(problem),
                None => Flow::Continue(()),
            },
            Ok(PluginMsg::Result { cmd_id, ok, reason, message }) => {
                if !self.devices.result(&cmd_id, ok, reason.as_deref()) {
                    self.actions.result(&cmd_id, ok, message.as_deref());
                }
                Flow::Continue(())
            }
            Err(_) => self.send(Problem::InvalidMessage.about(None)),
        }
    }

    async fn report(&mut self, report: Report) -> Option<ServerMsg> {
        let device_id = report.device_id.clone();
        let Some(device) = self.devices.get_mut(&device_id) else { return Some(Problem::UnknownDevice.about(Some(&device_id))) };
        if device.needs_lookup(&report, Instant::now()) {
            match find_episode(&self.state, self.caller.user_id, report.episode_id, report.is_youtube).await {
                Ok(found) => device.looked_up((report.episode_id, report.is_youtube), found, Instant::now()),
                Err(e) => {
                    tracing::warn!("Looking up the episode a plugin's device plays failed: {e}");
                    return Some(Problem::ServerError.about(Some(&device_id)));
                }
            }
        }
        let known = device.reported(report);
        self.changed.insert(device_id.clone());
        (!known).then(|| Problem::UnknownEpisode.about(Some(&device_id)))
    }

    // ---- the relay --------------------------------------------------------------------------

    /// Become the connection that holds the plugin's devices, and clear what an earlier one left.
    async fn take_over(&self) {
        let redis = &self.state.redis_client;
        if redis.is_shared() {
            if let Err(e) = redis.set_ex(&self.claim, self.id.as_str(), CLAIM_SECONDS).await {
                tracing::warn!("Claiming a plugin's devices failed: {e}");
            }
            announce_plugin(&self.state, self.caller.plugin_id).await;
        }
        let prefix = relay_prefix(self.caller.plugin_id);
        let listed = redis.get_now_playing_devices(self.caller.user_id).await.unwrap_or_default();
        let left: Vec<String> = listed.into_iter().map(|d| d.device_id).filter(|id| id.starts_with(&prefix)).collect();
        if !left.is_empty() {
            update_speakers(&self.state, self.caller.user_id, Vec::new(), &left).await;
        }
    }

    /// Whether a newer connection, perhaps on another replica, took over.
    async fn still_ours(&self) -> Flow {
        let redis = &self.state.redis_client;
        if !redis.is_shared() {
            return Flow::Continue(());
        }
        match redis.get::<String>(&self.claim).await {
            Ok(Some(holder)) if holder != self.id => Flow::Break(End::Replaced),
            _ => Flow::Continue(()),
        }
    }

    async fn publish(&mut self) -> Flow {
        self.still_ours().await?;
        let now = chrono::Utc::now().timestamp();
        let changed = std::mem::take(&mut self.changed);
        let shown = changed.iter().filter_map(|id| Some(self.devices.get_mut(id)?.snapshot(now))).collect();
        update_speakers(&self.state, self.caller.user_id, shown, &[]).await;
        Flow::Continue(())
    }

    /// Keep the devices listed.
    async fn keep(&mut self) -> Flow {
        self.still_ours().await?;
        let redis = &self.state.redis_client;
        if redis.is_shared() && !redis.expire(&self.claim, CLAIM_SECONDS).await.unwrap_or(true) {
            // Never over a newer connection's claim.
            let _ = redis.set_nx_ex(&self.claim, self.id.as_str(), CLAIM_SECONDS).await;
        }
        for id in self.devices.ids() {
            let Some(device) = self.devices.get_mut(&id) else { continue };
            if !redis.touch_now_playing(self.caller.user_id, &device.relay_id).await.unwrap_or(true) {
                self.changed.insert(id);
            }
        }
        Flow::Continue(())
    }

    /// Take the devices off the relay, unless they're a newer connection's now.
    async fn let_go(mut self, end: End) {
        // Whoever waits for an action hears now that it's offline.
        self.actions = Actions::default();
        let user_id = self.caller.user_id;
        let mut gone = Vec::new();
        for device in self.devices.take_all() {
            if self.state.now_playing_manager.remove_speaker(user_id, &device.relay_id, device.conn_id).await {
                gone.push(device.relay_id);
            }
        }
        if end != End::Replaced && self.still_ours().await.is_continue() {
            if self.state.redis_client.is_shared() {
                let _ = self.state.redis_client.delete(&self.claim).await;
            }
            if !gone.is_empty() {
                update_speakers(&self.state, user_id, Vec::new(), &gone).await;
            }
        }
    }
}

/// The user's episode as the server knows it.
async fn find_episode(state: &AppState, user_id: i32, episode_id: i32, is_youtube: bool) -> AppResult<Option<Episode>> {
    let db = &state.db_pool;
    let mut episode_id = episode_id;
    if !is_youtube {
        // The plugin may still know it by the id it had before it was merged.
        episode_id = current_ids(&state.merged_episodes, db, &[episode_id]).await?.get(&episode_id).copied().unwrap_or(episode_id);
    }
    if !db.episode_belongs_to_user(episode_id, user_id, is_youtube).await? {
        return Ok(None);
    }
    let meta = db.get_episode_metadata(episode_id, user_id, false, is_youtube).await?;
    let text = |key: &str| meta[key].as_str().unwrap_or_default().to_string();
    Ok(Some(Episode {
        episode_id,
        title: clean_text(&text("episodetitle"), 300),
        artwork: Some(text("episodeartwork")).filter(|a| !a.is_empty()).unwrap_or_else(|| text("artworkurl")),
        duration: meta["episodeduration"].as_f64().unwrap_or_default().max(0.0),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_newer_connection_waits_for_the_older_to_let_go() {
        let all = Arc::new(PluginConnections::default());
        let first = all.enter(1).await;
        let second = {
            let all = all.clone();
            tokio::spawn(async move { all.enter(1).await })
        };
        first.replaced.notified().await;
        assert!(!second.is_finished());
        all.leave(1, first);
        let second = second.await.unwrap();
        assert!(timeout(Duration::from_millis(20), second.replaced.notified()).await.is_err(), "the older one's leaving isn't about it");
        all.recheck(1);
        timeout(Duration::from_secs(1), second.recheck.notified()).await.expect("still there");
        all.leave(1, second);
        assert!(all.0.lock().unwrap().is_empty());
    }

    #[test]
    fn every_end_but_a_lost_connection_has_its_own_code() {
        let ends = [End::Replaced, End::Revoked, End::TooFast, End::TooSlow, End::TooLarge, End::TooManyDevices];
        let codes: BTreeSet<u16> = ends.iter().map(|e| e.frame().unwrap().code).collect();
        assert_eq!(codes.len(), ends.len());
        assert!(End::Gone.frame().is_none());
    }
}
