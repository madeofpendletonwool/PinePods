//! Speakers and TVs: Chromecast and UPnP/DLNA devices as devices on the now-playing relay.
//!
//! This server is the bridge. It finds the devices, holds the connection to each, and registers
//! it with the relay ([`crate::handlers::nowplaying`]) for every user who may use it, so every
//! app gets them in its device list and controls them like any other device. The web app needs no
//! Google script, a phone can leave the house without stopping the music, and progress is
//! recorded once, here.
//!
//! * [`discovery`] finds devices; an admin can also add one by address, for networks multicast
//!   doesn't reach (Docker's bridge network, another VLAN).
//! * [`driver`] is what a device can be asked, [`chromecast`] and [`upnp`] do it.
//! * [`device`] runs one device: the session, queue, skips, sleep timer, progress.
//! * [`source`] decides what address a device plays from.
//!
//! Casting is off until an admin turns it on. Admins can then use the devices, other users once
//! an admin allows them. A user sees that a device is in use, not by whom or with what. Devices
//! are on private addresses, so their network has to be a trusted one ([`super::url_guard`]).
//!
//! With several API processes one holds a lease in Valkey and runs the devices; the relay
//! already carries commands to whichever process has a device.

pub mod chromecast;
pub mod db;
pub mod device;
pub mod discovery;
pub mod driver;
pub mod source;
pub mod tracker;
pub mod upnp;

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::{oneshot, Notify};
use tracing::{debug, info, warn};

use self::db::{Device, Found, Kind};
use self::device::{Handle, Msg};
use self::source::Listening;
use crate::error::AppResult;
use crate::services::trusted_networks::{self, Suggestion};
use crate::services::url_guard;
use crate::AppState;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CastConfig {
    /// Where to ask for Cast devices; `None` never searches.
    pub mdns: Option<SocketAddr>,
    /// Where to ask for UPnP renderers.
    pub ssdp: Option<SocketAddr>,
    /// The ports a single device is asked on when it's added by address.
    pub mdns_port: u16,
    pub ssdp_port: u16,
    /// How long to wait for answers.
    pub search_time: Duration,
    /// How often a device is looked at, playing and idle.
    pub poll: Duration,
    pub idle_poll: Duration,
    /// How long a device may be silent before it counts as gone.
    pub offline_after: Duration,
    /// How long a device may say it plays without getting anywhere.
    pub stuck_after: Duration,
    /// How long the sender of a command waits for a device to carry it out.
    pub answer_within: Duration,
    /// How long a paused device is kept.
    pub release_after: Duration,
    pub lease_key: String,
}

impl CastConfig {
    /// `CAST_DISCOVERY=false` never sends multicast; devices can still be added by address.
    pub fn from_env() -> Self {
        let search = crate::config::env_switch("CAST_DISCOVERY");
        Self {
            mdns: search.then(|| SocketAddr::from(([224, 0, 0, 251], 5353))),
            ssdp: search.then(|| SocketAddr::from(([239, 255, 255, 250], 1900))),
            ..Self::default()
        }
    }
}

/// Without searching.
impl Default for CastConfig {
    fn default() -> Self {
        Self {
            mdns: None,
            ssdp: None,
            mdns_port: 5353,
            ssdp_port: 1900,
            search_time: Duration::from_secs(4),
            poll: Duration::from_secs(1),
            idle_poll: Duration::from_secs(20),
            offline_after: Duration::from_secs(30),
            stuck_after: Duration::from_secs(60),
            answer_within: Duration::from_secs(45),
            release_after: Duration::from_secs(30 * 60),
            lease_key: "cast:leader".into(),
        }
    }
}

const LEASE_SECONDS: u64 = 30;
const RECONCILE_EVERY: Duration = Duration::from_secs(10);
const SEARCH_EVERY: Duration = Duration::from_secs(5 * 60);

/// A device a search found on a network the server may not reach.
#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct BlockedDevice {
    /// Its name, if it gave one.
    pub name: Option<String>,
    pub address: String,
    /// What to add to the trusted networks to use it.
    pub suggestions: Vec<Suggestion>,
}

struct Inner {
    config: CastConfig,
    server: Listening,
    changed: Notify,
    stopping: AtomicBool,
    handles: tokio::sync::Mutex<BTreeMap<i32, Handle>>,
    blocked: Mutex<Vec<BlockedDevice>>,
    /// One search or addition at a time, so a device isn't stored twice.
    looking: tokio::sync::Mutex<()>,
}

#[derive(Clone)]
pub struct CastHub(Arc<Inner>);

impl CastHub {
    pub fn new(config: CastConfig, listening: Listening) -> Self {
        // The container's web server is in front of the API.
        let server = if source::in_container() { Listening { v4: Some(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 8040)), v6: None } } else { listening };
        Self(Arc::new(Inner { config, server, changed: Notify::new(), stopping: AtomicBool::new(false), handles: Default::default(), blocked: Default::default(), looking: Default::default() }))
    }

    pub fn config(&self) -> &CastConfig {
        &self.0.config
    }

    pub fn server(&self) -> Listening {
        self.0.server
    }

    /// Settings, users or devices changed: act on it now rather than at the next look.
    pub fn changed(&self) {
        self.0.changed.notify_one();
    }

    /// A device asked for a link, so it can reach this server.
    pub async fn note_fetch(&self, state: &AppState, token_hash: &str) {
        let _ = state.redis_client.set_ex(&format!("cast:fetched:{token_hash}"), 1, 600).await;
    }

    pub async fn was_fetched(&self, state: &AppState, token_hash: &str) -> bool {
        // Unknown isn't "no".
        state.redis_client.exists(&format!("cast:fetched:{token_hash}")).await.unwrap_or(true)
    }

    pub fn blocked(&self) -> Vec<BlockedDevice> {
        self.0.blocked.lock().unwrap().clone()
    }

    /// The devices that answer, as far as this process runs them.
    pub async fn online(&self) -> Vec<i32> {
        self.0.handles.lock().await.iter().filter(|(_, h)| h.online.load(Ordering::Relaxed)).map(|(id, _)| *id).collect()
    }

    /// Let go of every device but leave them playing; the next process picks them up.
    pub async fn detach(&self) {
        self.close_all(Msg::Detach).await;
    }

    /// The process is stopping: leave the devices to the next one, right away.
    pub async fn stop(&self, state: &AppState) {
        self.0.stopping.store(true, Ordering::Relaxed);
        self.detach().await;
        let (redis, key) = (&state.redis_client, &self.config().lease_key);
        if redis.is_shared() && redis.get::<String>(key).await.ok().flatten() == Some(state.instance_id.to_string()) {
            let _ = redis.delete(key).await;
        }
    }

    fn stopping(&self) -> bool {
        self.0.stopping.load(Ordering::Relaxed)
    }

    async fn close_all(&self, msg: fn(oneshot::Sender<()>) -> Msg) {
        let handles = std::mem::take(&mut *self.0.handles.lock().await);
        futures::future::join_all(handles.into_values().map(|h| close(h, msg))).await;
    }
}

async fn close(handle: Handle, msg: fn(oneshot::Sender<()>) -> Msg) {
    let (tx, rx) = oneshot::channel();
    if handle.tx.send(msg(tx)).is_ok() {
        // Busy with a device that doesn't answer: it finishes by itself.
        let _ = tokio::time::timeout(Duration::from_secs(5), rx).await;
    }
}

/// Run the devices for as long as the process lives.
pub fn spawn(state: AppState) {
    if state.config.demo.enabled {
        return;
    }
    tokio::spawn(async move {
        let hub = state.cast.clone();
        let mut searched: Option<Instant> = None;
        while !hub.stopping() {
            match reconcile(&hub, &state).await {
                Ok(true) if searched.is_none_or(|at| at.elapsed() >= SEARCH_EVERY) => {
                    searched = Some(Instant::now());
                    let (state, hub) = (state.clone(), hub.clone());
                    tokio::spawn(async move {
                        if let Err(e) = search(&state).await {
                            warn!("Looking for speakers and TVs failed: {e}");
                        }
                        hub.changed();
                    });
                }
                Ok(true) => {}
                Ok(false) => searched = None,
                Err(e) => warn!("Speakers and TVs: {e}"),
            }
            tokio::select! {
                _ = hub.0.changed.notified() => {}
                _ = tokio::time::sleep(RECONCILE_EVERY) => {}
            }
        }
    });
}

/// Whether this process is the one that runs the devices.
async fn holds_lease(hub: &CastHub, state: &AppState) -> bool {
    if !state.redis_client.is_shared() {
        return true;
    }
    let (redis, key, me) = (&state.redis_client, &hub.config().lease_key, state.instance_id.to_string());
    if redis.set_nx_ex(key, me.clone(), LEASE_SECONDS).await.unwrap_or(false) {
        return true;
    }
    match redis.get::<String>(key).await {
        Ok(Some(holder)) if holder == me => redis.expire(key, LEASE_SECONDS).await.unwrap_or(false),
        _ => false,
    }
}

/// Make the running devices match the settings. Returns whether casting is on here.
async fn reconcile(hub: &CastHub, state: &AppState) -> AppResult<bool> {
    if !db::settings(&state.db_pool).await?.enabled {
        hub.close_all(Msg::Shutdown).await;
        return Ok(false);
    }
    if !holds_lease(hub, state).await {
        hub.close_all(Msg::Detach).await;
        return Ok(false);
    }
    let users: Vec<i32> = db::users(&state.db_pool).await?.into_iter().filter(|u| u.allowed).map(|u| u.user_id).collect();
    let devices: Vec<Device> = db::devices(&state.db_pool).await?.into_iter().filter(|d| d.enabled).collect();
    let mut handles = hub.0.handles.lock().await;
    if hub.stopping() {
        return Ok(false);
    }
    let mut closing = Vec::new();
    let gone: Vec<i32> = handles.keys().copied().filter(|id| !devices.iter().any(|d| d.id == *id)).collect();
    for id in gone {
        closing.extend(handles.remove(&id).map(|h| (h, Msg::Shutdown as fn(_) -> _)));
    }
    for device in devices {
        // At another address it needs a new connection; the session carries over.
        let moved = handles.get(&device.id).is_some_and(|h| h.tx.is_closed() || (&h.device.address, h.device.video) != (&device.address, device.video));
        if moved {
            let old = handles.remove(&device.id).unwrap();
            close(old, Msg::Detach).await;
        }
        match handles.get_mut(&device.id) {
            Some(h) => {
                let _ = h.tx.send(Msg::Users(users.clone()));
                if h.device.name != device.name {
                    let _ = h.tx.send(Msg::Renamed(device.name.clone()));
                    h.device.name = device.name;
                }
            }
            None => {
                handles.insert(device.id, device::spawn(hub.clone(), state.clone(), device, users.clone()));
            }
        }
    }
    drop(handles);
    for (handle, msg) in closing {
        close(handle, msg).await;
    }
    Ok(true)
}

/// The address behind a device's `address`.
pub async fn device_ip(address: &str) -> Option<IpAddr> {
    let url = if address.contains("://") { address.to_string() } else { format!("http://{address}") };
    let url = url::Url::parse(&url).ok()?;
    let host = url.host_str()?.trim_start_matches('[').trim_end_matches(']').to_string();
    if let Ok(ip) = host.parse() {
        return Some(ip);
    }
    tokio::net::lookup_host((host, 0)).await.ok()?.next().map(|a| a.ip())
}

/// `None` when the server may reach `address`, else what trusting it takes.
async fn blocked(address: &str) -> Option<Vec<Suggestion>> {
    let report = url_guard::explain(address).await;
    (!report.allowed).then(|| trusted_networks::suggestions(&report))
}

/// Search the network and remember what's found.
pub async fn search(state: &AppState) -> AppResult<()> {
    let _one = state.cast.0.looking.lock().await;
    let config = state.cast.config().clone();
    let cast = async {
        match config.mdns {
            Some(to) => discovery::find_cast(to, config.search_time).await,
            None => Ok(Vec::new()),
        }
    };
    let renderers = async {
        match config.ssdp {
            Some(to) => discovery::find_renderers(to, config.search_time).await,
            None => Ok(Vec::new()),
        }
    };
    let (cast, renderers) = tokio::join!(cast, renderers);
    let mut out_of_reach = Vec::new();
    let mut found: Vec<Found> = Vec::new();
    for device in cast.unwrap_or_else(|e| {
        debug!("Asking for Cast devices failed: {e}");
        Vec::new()
    }) {
        match blocked(&device.address).await {
            Some(suggestions) => out_of_reach.push(BlockedDevice { name: Some(device.name), address: device.address, suggestions }),
            None => found.push(device),
        }
    }
    let locations = renderers.unwrap_or_else(|e| {
        debug!("Asking for UPnP devices failed: {e}");
        Vec::new()
    });
    let looked = futures::future::join_all(locations.into_iter().map(|location| async move {
        match blocked(&location).await {
            Some(suggestions) => Err(Some(BlockedDevice { name: None, address: location, suggestions })),
            None => upnp::identify(&location).await.map_err(|e| {
                debug!("A UPnP device wasn't usable: {e}");
                None
            }),
        }
    }));
    for result in looked.await {
        match result {
            Ok(device) => found.push(device),
            Err(Some(b)) => out_of_reach.push(b),
            Err(None) => {}
        }
    }
    info!("Found {} speakers and TVs, {} more on networks that aren't trusted", found.len(), out_of_reach.len());
    *state.cast.0.blocked.lock().unwrap() = out_of_reach;
    for device in found {
        db::save_found(&state.db_pool, &device, false).await?;
    }
    Ok(())
}

/// Why a device couldn't be added.
pub enum AddError {
    /// Not something that could be an address.
    Invalid,
    /// On a network the server may not reach.
    NotTrusted(Vec<Suggestion>),
    /// Nothing there plays audio.
    NotFound,
    Db(crate::error::AppError),
}

/// Add the device at an address: `192.168.1.20`, `tv.lan`, `192.168.1.20:8009` or the address of
/// a UPnP description.
pub async fn add(state: &AppState, raw: &str) -> Result<Device, AddError> {
    let raw = raw.trim();
    let url = if raw.contains("://") { raw.to_string() } else { format!("http://{raw}") };
    let url = url::Url::parse(&url).ok().filter(|u| u.scheme() == "http" && u.host_str().is_some() && raw.len() <= 500).ok_or(AddError::Invalid)?;
    if let Some(suggestions) = blocked(url.as_str()).await {
        return Err(if suggestions.is_empty() { AddError::NotFound } else { AddError::NotTrusted(suggestions) });
    }
    let host = url.host_str().unwrap_or_default().to_string();
    let found = if url.path() != "/" {
        upnp::identify(url.as_str()).await.ok()
    } else {
        let (cast, renderer) = tokio::join!(cast_at(state, &host, url.port()), renderer_at(state, &host, url.port()));
        // Many TVs answer to both; Cast can do more.
        cast.or(renderer)
    };
    let found = found.ok_or(AddError::NotFound)?;
    let _one = state.cast.0.looking.lock().await;
    db::save_found(&state.db_pool, &found, true).await.map_err(AddError::Db)
}

async fn cast_at(state: &AppState, host: &str, port: Option<u16>) -> Option<Found> {
    let address = format!("{host}:{}", port.unwrap_or(8009));
    chromecast::Chromecast::connect(&address).await.map_err(|e| debug!("No Cast device at the address: {e}")).ok()?;
    let config = state.cast.config();
    if port.is_none() {
        if let Some(ip) = device_ip(host).await {
            let answers = discovery::find_cast(SocketAddr::new(ip, config.mdns_port), Duration::from_millis(1500)).await.unwrap_or_default();
            if let Some(known) = answers.into_iter().find(|d| d.address.ends_with(":8009")) {
                return Some(Found { address, ..known });
            }
        }
    }
    let (name, model) = upnp::cast_name(host).await.unwrap_or_else(|| (format!("Chromecast {host}"), None));
    Some(Found { kind: Kind::Cast, key: format!("cast@{address}"), name, model, address, video: true })
}

/// Where common players keep their description, for those that only answer multicast.
const DESCRIPTIONS: [(u16, &str); 5] = [
    (49494, "/description.xml"),
    (49152, "/description.xml"),
    (1400, "/xml/device_description.xml"),
    (8080, "/description.xml"),
    (9197, "/dmr"),
];

async fn renderer_at(state: &AppState, host: &str, port: Option<u16>) -> Option<Found> {
    let ip = device_ip(host).await?;
    let to = SocketAddr::new(ip, port.unwrap_or(state.cast.config().ssdp_port));
    for location in discovery::find_renderers(to, Duration::from_secs(3)).await.unwrap_or_default() {
        if let Ok(found) = upnp::identify(&location).await {
            return Some(found);
        }
    }
    let usual = DESCRIPTIONS.iter().map(|(usual, path)| (port.unwrap_or(*usual), path));
    let looked = usual.map(|(port, path)| async move { upnp::identify(&format!("http://{}{path}", SocketAddr::new(ip, port))).await.ok() });
    futures::future::join_all(looked).await.into_iter().flatten().next()
}
