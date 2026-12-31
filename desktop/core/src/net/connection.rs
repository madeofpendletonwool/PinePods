use std::collections::{BTreeSet, HashMap};
use std::net::{IpAddr, UdpSocket};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use reqwest::Url;
use reqwest::header::HeaderMap;
use tokio::sync::watch;

use super::headers::to_map;
use super::identity::{self, AddressCheck, ServerProof};
use super::store::{self, Saved, Secrets};
use super::{CustomHeader, NetError};

/// How long the preferred address gets before the other one is tried as well.
const HEAD_START: Duration = Duration::from_millis(1500);
/// A check older than this is repeated the next time the server is used. Shorter for
/// plain http, where only the check says who is answering.
const MAX_AGE: Duration = Duration::from_secs(30 * 60);
const MAX_AGE_HTTP: Duration = Duration::from_secs(5 * 60);
/// How often to look, while in use, whether the computer moved to another network.
const NETWORK_LOOK: Duration = Duration::from_secs(10);
/// Failures closer together than this share one check.
const MIN_CHECK_INTERVAL: Duration = Duration::from_secs(3);

/// Where to send a request for the user's server.
pub(super) struct Route {
    pub url: Url,
    pub address: String,
    pub headers: HeaderMap,
}

/// What settings pages show.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConnectionInfo {
    /// The address the user signed in with.
    pub server: Option<String>,
    pub alternate: Option<String>,
    pub prefer_alternate: bool,
    /// The address requests go to now; `None` when neither can be used.
    pub active: Option<String>,
    /// What the last check found, by address.
    pub results: HashMap<String, AddressCheck>,
    pub header_names: Vec<String>,
}

impl ConnectionInfo {
    /// A server answers, but it can't be told that it is the user's own.
    pub fn needs_confirmation(&self) -> bool {
        self.alternate.is_some()
            && self.active.is_none()
            && self
                .results
                .values()
                .any(|r| matches!(r, AddressCheck::DifferentServer | AddressCheck::Unconfirmed))
    }
}

#[derive(Default)]
struct State {
    server: Option<String>,
    /// The server being signed in to, so the headers reach it before there's an account.
    sign_in: Option<String>,
    alternate: Option<String>,
    prefer_alternate: bool,
    headers: Vec<CustomHeader>,
    header_map: HeaderMap,
    proof: Option<ServerProof>,
    confirmed: BTreeSet<String>,
    active: Option<String>,
    /// `active` may no longer be the user's server and must be checked first.
    stale: bool,
    checked_at: Option<Instant>,
    failure_at: Option<Instant>,
    looked_at: Option<Instant>,
    network: Option<Option<IpAddr>>,
    results: HashMap<String, AddressCheck>,
    /// Write changes to disk and the credential store.
    persist: bool,
}

impl State {
    fn active_address(&self) -> Option<&String> {
        if self.server.is_some() && self.alternate.is_some() {
            self.active.as_ref().filter(|_| !self.stale)
        } else {
            self.server.as_ref()
        }
    }

    fn base_of(&self, url: &Url) -> Option<String> {
        let sign_in = self.sign_in.as_ref().filter(|_| self.server.is_none());
        [self.server.as_ref(), self.alternate.as_ref(), sign_in]
            .into_iter()
            .flatten()
            .find(|a| Url::parse(a).is_ok_and(|base| is_under(url, &base)))
            .cloned()
    }

    fn mark_stale(&mut self) {
        if self
            .active
            .as_ref()
            .is_some_and(|a| a.starts_with("http://"))
        {
            self.stale = true;
        }
    }
}

/// The one place that knows how to reach the user's server.
pub struct Connection {
    state: Mutex<State>,
    /// Held while addresses are being checked, so callers share one check.
    checking: tokio::sync::Mutex<()>,
    changed: watch::Sender<u64>,
    /// Counts requests that didn't get through to the server.
    doubts: watch::Sender<u64>,
    /// Never follows redirects or carries credentials.
    http: Option<reqwest::Client>,
}

static GLOBAL: LazyLock<Arc<Connection>> = LazyLock::new(|| Arc::new(Connection::new()));

impl Default for Connection {
    fn default() -> Self {
        Self::new()
    }
}

impl Connection {
    pub fn global() -> Arc<Self> {
        GLOBAL.clone()
    }

    pub fn new() -> Self {
        Self {
            state: Mutex::default(),
            checking: tokio::sync::Mutex::new(()),
            changed: watch::channel(0).0,
            doubts: watch::channel(0).0,
            http: reqwest::Client::builder()
                .user_agent(crate::identity::user_agent())
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .ok(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn notify(&self) {
        self.changed.send_modify(|v| *v += 1);
    }

    /// Changes whenever [`info`](Self::info) might.
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// A request didn't get through to the server.
    pub(crate) fn doubt(&self) {
        self.doubts.send_modify(|v| *v += 1);
    }

    pub(super) fn doubts(&self) -> watch::Receiver<u64> {
        self.doubts.subscribe()
    }

    pub fn info(&self) -> ConnectionInfo {
        let s = self.lock();
        ConnectionInfo {
            server: s.server.clone(),
            alternate: s.alternate.clone(),
            prefer_alternate: s.prefer_alternate,
            active: s.active_address().cloned(),
            results: s.results.clone(),
            header_names: s.headers.iter().map(|h| h.name.clone()).collect(),
        }
    }

    pub fn headers(&self) -> Vec<CustomHeader> {
        self.lock().headers.clone()
    }

    /// The address to put in links for other people or a browser: one that works away
    /// from the local network, if there is one.
    pub fn public_address(&self, server: &str) -> String {
        let s = self.lock();
        match (&s.server, &s.alternate) {
            (Some(main), Some(other)) if main == server && is_local(main) && !is_local(other) => {
                other.clone()
            }
            _ => server.to_string(),
        }
    }

    /// Uses `server` from now on, with what was saved for it. With `persist` off
    /// (a key given from outside), nothing is read from or written to disk.
    pub fn open(&self, server: &str, persist: bool) {
        let mut s = self.lock();
        if s.server.as_deref() == Some(server) {
            return;
        }
        // Headers typed on the sign-in screen belong to the account now.
        let typed = if s.sign_in.as_deref() == Some(server) {
            std::mem::take(&mut s.headers)
        } else {
            Vec::new()
        };
        *s = State {
            server: Some(server.to_string()),
            persist,
            ..State::default()
        };
        if persist && let Some((saved, secrets)) = store::load(server) {
            s.alternate = saved.alternate;
            s.prefer_alternate = saved.prefer_alternate;
            s.confirmed = saved.confirmed;
            s.headers = secrets.headers;
            s.proof = secrets.proof;
        }
        let secrets_changed = !typed.is_empty() && typed != s.headers;
        if !typed.is_empty() {
            s.headers = typed;
        }
        s.header_map = to_map(&s.headers);
        if secrets_changed {
            save(&s, true);
        }
        drop(s);
        self.notify();
    }

    /// Forgets `server` and everything that belonged to it.
    pub fn close(&self, server: &str) {
        let mut s = self.lock();
        if s.server.as_deref() != Some(server) {
            return;
        }
        if s.persist {
            store::clear(server);
        }
        *s = State::default();
        drop(s);
        self.notify();
    }

    /// The address being signed in to and the headers it needs.
    pub fn set_sign_in(&self, server: &str, headers: Vec<CustomHeader>) {
        *self.lock() = State {
            sign_in: Some(server.to_string()),
            header_map: to_map(&headers),
            headers,
            ..State::default()
        };
    }

    pub fn set_headers(&self, headers: Vec<CustomHeader>) {
        let mut s = self.lock();
        s.header_map = to_map(&headers);
        s.headers = headers;
        save(&s, true);
        drop(s);
        self.notify();
    }

    /// Whether `url` is on the user's server.
    pub(super) fn is_ours(&self, url: &Url) -> bool {
        self.lock().base_of(url).is_some()
    }

    /// Where to send a request for `url`: `None` when it isn't on the server.
    pub(super) async fn route(self: &Arc<Self>, url: &Url) -> Result<Option<Route>, NetError> {
        let base = {
            let s = self.lock();
            let Some(base) = s.base_of(url) else {
                return Ok(None);
            };
            if s.alternate.is_none() || s.server.is_none() {
                return Ok(Some(Route {
                    url: url.clone(),
                    address: base,
                    headers: s.header_map.clone(),
                }));
            }
            base
        };
        self.ensure_checked().await;
        let s = self.lock();
        let address = s.active_address().cloned().ok_or(NetError::NoAddress)?;
        let url = rebase(url, &base, &address).unwrap_or_else(|| url.clone());
        Ok(Some(Route {
            url,
            address,
            headers: s.header_map.clone(),
        }))
    }

    /// The web socket form of [`route`](Self::route): the URL and extra headers.
    pub async fn socket_route(
        self: &Arc<Self>,
        url: &str,
    ) -> Result<(String, HeaderMap), NetError> {
        let Ok(parsed) = Url::parse(url) else {
            return Ok((url.to_string(), HeaderMap::new()));
        };
        Ok(match self.route(&parsed).await? {
            Some(route) => {
                let secure = route.address.starts_with("https://");
                let rest = route
                    .url
                    .as_str()
                    .split_once("://")
                    .map(|(_, r)| r)
                    .unwrap_or_default();
                let scheme = if secure { "wss" } else { "ws" };
                (format!("{scheme}://{rest}"), route.headers)
            }
            None => (url.to_string(), HeaderMap::new()),
        })
    }

    /// Brings the choice up to date if there's a reason to. Work happens only while
    /// the server is being used; nothing polls in the background.
    async fn ensure_checked(self: &Arc<Self>) {
        let wait = {
            let mut s = self.lock();
            let now = Instant::now();
            if s.active_address().is_some()
                && s.looked_at
                    .is_none_or(|at| now.duration_since(at) > NETWORK_LOOK)
            {
                s.looked_at = Some(now);
                let network = Some(outgoing_address());
                if s.network.is_some() && s.network != network {
                    s.mark_stale();
                }
                s.network = network;
            }
            let age = s.checked_at.map(|at| now.duration_since(at));
            match s.active_address() {
                None => s.stale || age.is_none_or(|a| a >= MIN_CHECK_INTERVAL),
                Some(active) => {
                    let http = active.starts_with("http://");
                    // On the second choice, look more often whether the first is back.
                    let second_choice = Some(active)
                        != if s.prefer_alternate {
                            s.alternate.as_ref()
                        } else {
                            s.server.as_ref()
                        };
                    let max = if http || second_choice {
                        MAX_AGE_HTTP
                    } else {
                        MAX_AGE
                    };
                    if age.is_some_and(|a| a <= max) {
                        false
                    } else if http || age.is_none() {
                        true
                    } else {
                        // Its certificate vouches for it, so don't hold this request up.
                        s.checked_at = Some(now);
                        let connection = self.clone();
                        tokio::spawn(async move { connection.recheck().await });
                        false
                    }
                }
            }
        };
        if wait {
            self.recheck().await;
        }
    }

    /// A request to `address` failed at the network level. Returns once there is a
    /// current answer to which address works.
    pub(super) async fn report_failure(&self, address: &str) {
        {
            let mut s = self.lock();
            if s.alternate.is_none() || s.active_address().map(String::as_str) != Some(address) {
                return;
            }
            let now = Instant::now();
            if s.failure_at
                .is_some_and(|at| now.duration_since(at) < MIN_CHECK_INTERVAL)
            {
                return;
            }
            s.failure_at = Some(now);
        }
        self.recheck().await;
    }

    /// Works out which address to use, joining a check already running.
    pub async fn recheck(&self) {
        let before = self.lock().checked_at;
        let _guard = self.checking.lock().await;
        {
            let mut s = self.lock();
            if s.alternate.is_none() || s.server.is_none() {
                return;
            }
            // Someone else finished one while this waited.
            if s.checked_at != before && !s.stale {
                return;
            }
            s.network = Some(outgoing_address());
            s.looked_at = Some(Instant::now());
        }
        let chosen = self.choose().await;
        let mut s = self.lock();
        if s.alternate.is_none() {
            return;
        }
        s.checked_at = Some(Instant::now());
        s.stale = false;
        if s.active != chosen {
            tracing::info!(
                "{}",
                match &chosen {
                    None => "no server address can be used",
                    Some(a) if Some(a) == s.server.as_ref() => "using the sign-in address",
                    Some(_) => "using the second server address",
                }
            );
        }
        s.active = chosen;
        drop(s);
        self.notify();
    }

    async fn choose(&self) -> Option<String> {
        let (preferred, other) = {
            let mut s = self.lock();
            s.results.clear();
            let (server, alternate) = (s.server.clone()?, s.alternate.clone()?);
            if s.prefer_alternate {
                (alternate, server)
            } else {
                (server, alternate)
            }
        };
        let first = self.check(&preferred);
        tokio::pin!(first);
        let use_preferred = match tokio::time::timeout(HEAD_START, &mut first).await {
            Ok(true) => Some(true),
            Ok(false) => self.check(&other).await.then_some(false),
            Err(_) => {
                let second = self.check(&other);
                tokio::pin!(second);
                tokio::select! {
                    ok = &mut first => {
                        if ok { Some(true) } else { second.await.then_some(false) }
                    }
                    ok = &mut second => {
                        if ok { Some(false) } else { first.await.then_some(true) }
                    }
                }
            }
        };
        use_preferred.map(|p| if p { preferred.clone() } else { other.clone() })
    }

    async fn check(&self, address: &str) -> bool {
        self.look(address).await == AddressCheck::Ok
    }

    async fn look(&self, address: &str) -> AddressCheck {
        let Some(http) = &self.http else {
            return AddressCheck::Unreachable;
        };
        let (proof, headers, confirmed) = {
            let s = self.lock();
            (
                s.proof.clone(),
                s.header_map.clone(),
                s.confirmed.contains(address),
            )
        };
        let mut found = identity::check(http, address, proof.as_ref(), &headers, confirmed).await;
        let mut s = self.lock();
        // With nothing to compare yet, the address signed in with is used as it would
        // be on its own, and the second one waits.
        if found == AddressCheck::Unconfirmed
            && proof.is_none()
            && s.server.as_deref() == Some(address)
        {
            found = AddressCheck::Ok;
        }
        s.results.insert(address.to_string(), found);
        if found == AddressCheck::Ok
            && address.starts_with("https://")
            && s.confirmed.insert(address.to_string())
        {
            save(&s, false);
        }
        found
    }

    pub(crate) fn proof(&self) -> Option<ServerProof> {
        self.lock().proof.clone()
    }

    pub(crate) fn set_proof(&self, proof: Option<ServerProof>) {
        let mut s = self.lock();
        if s.proof != proof {
            s.proof = proof;
            save(&s, true);
        }
    }

    /// Whether the share link needs making again: missing, running out, or unknown to
    /// a server that answered.
    pub(crate) fn proof_needs_work(&self, now_ms: i64) -> bool {
        const RENEW_BELOW: i64 = 60 * 24 * 60 * 60 * 1000;
        let s = self.lock();
        s.alternate.is_some()
            && (s
                .proof
                .as_ref()
                .is_none_or(|p| p.expires - now_ms < RENEW_BELOW)
                || s.results
                    .values()
                    .any(|r| *r == AddressCheck::DifferentServer))
    }

    /// Checks `address` and makes it the second address, unless something else than
    /// the user's server answers there. Make the share link first, so there is
    /// something to recognize the server by.
    pub async fn set_alternate(&self, address: &str) -> AddressCheck {
        self.lock().confirmed.remove(address);
        let found = self.look(address).await;
        if matches!(
            found,
            AddressCheck::NotPinepods | AddressCheck::DifferentServer
        ) {
            self.lock().results.remove(address);
            return found;
        }
        {
            let mut s = self.lock();
            let before = s.active_address().cloned();
            if let Some(b) = before.as_ref().filter(|b| b.starts_with("https://")) {
                s.confirmed.insert(b.clone());
            }
            // Keep going where the account already works until the check says otherwise.
            s.active = before;
            s.stale = false;
            s.alternate = Some(address.to_string());
            s.checked_at = None;
            save(&s, false);
        }
        self.recheck().await;
        found
    }

    pub fn remove_alternate(&self) {
        let mut s = self.lock();
        s.alternate = None;
        s.prefer_alternate = false;
        s.active = None;
        s.stale = false;
        s.confirmed.clear();
        s.results.clear();
        s.proof = None;
        save(&s, true);
        drop(s);
        self.notify();
    }

    pub async fn prefer_alternate(&self, prefer: bool) {
        {
            let mut s = self.lock();
            s.prefer_alternate = prefer;
            s.checked_at = None;
            save(&s, false);
        }
        self.recheck().await;
    }

    /// The user says `address` is their server although it couldn't be confirmed, for
    /// example after restoring a backup. The share link is made again there.
    pub fn trust(&self, address: &str) {
        let mut s = self.lock();
        if s.server.as_deref() != Some(address) && s.alternate.as_deref() != Some(address) {
            return;
        }
        s.proof = None;
        s.checked_at = Some(Instant::now());
        s.results = HashMap::from([(address.to_string(), AddressCheck::Ok)]);
        s.active = Some(address.to_string());
        s.stale = false;
        save(&s, true);
        drop(s);
        self.notify();
    }

    #[cfg(test)]
    pub(super) fn pretend_network_changed(&self) {
        self.lock().mark_stale();
    }
}

fn save(s: &State, secrets_changed: bool) {
    let (Some(server), true) = (&s.server, s.persist) else {
        return;
    };
    store::save(
        Saved {
            server: server.clone(),
            alternate: s.alternate.clone(),
            prefer_alternate: s.prefer_alternate,
            confirmed: s.confirmed.clone(),
            ..Saved::default()
        },
        Secrets {
            headers: s.headers.clone(),
            proof: s.proof.clone(),
        },
        secrets_changed,
    );
}

fn is_under(url: &Url, base: &Url) -> bool {
    let scheme = match url.scheme() {
        "ws" => "http",
        "wss" => "https",
        s => s,
    };
    if scheme != base.scheme()
        || url.host_str() != base.host_str()
        || url.port_or_known_default() != base.port_or_known_default()
    {
        return false;
    }
    let path = base.path().trim_end_matches('/');
    path.is_empty()
        || url.path() == path
        || url
            .path()
            .strip_prefix(path)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// `url` with its server address swapped for another.
fn rebase(url: &Url, from: &str, to: &str) -> Option<Url> {
    let from = Url::parse(from).ok()?;
    let rest = url.path().strip_prefix(from.path().trim_end_matches('/'))?;
    let mut out = Url::parse(&format!("{to}{rest}")).ok()?;
    out.set_query(url.query());
    Some(out)
}

/// Whether an address only works on the local network.
fn is_local(address: &str) -> bool {
    let Some(host) = Url::parse(address)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
    else {
        return false;
    };
    match host.trim_matches(['[', ']']).parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            let [a, b, ..] = ip.octets();
            // 100.64/10 is what Tailscale and other private networks hand out.
            ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || (a == 100 && b & 0xc0 == 64)
        }
        Ok(IpAddr::V6(ip)) => {
            ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local()
        }
        Err(_) => {
            !host.contains('.')
                || [".local", ".lan", ".home", ".internal", ".home.arpa"]
                    .iter()
                    .any(|s| host.ends_with(s))
        }
    }
}

/// This computer's address on the network it would reach the internet through; it
/// changes when the network does. Connecting a UDP socket sends nothing.
fn outgoing_address() -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    Some(socket.local_addr().ok()?.ip())
}
