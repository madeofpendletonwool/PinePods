// SSRF guard for server-side fetches of URLs that come from users or feeds (feed, enclosure,
// artwork, chapters and transcript URLs). Only http/https is allowed, and only to public
// addresses, unless the admin trusts the network or host name (TrustedNetworks).
//
// Two layers: `ensure_safe_public_url_async` checks a URL up front, which gives a readable error
// and covers IP-literal hosts; `guarded_client` resolves every host name at connect time through
// the same rules, so a name can't pass the check and then resolve somewhere else (DNS rebinding)
// and redirects can't lead anywhere the guard would refuse.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::sync::{Arc, LazyLock, RwLock};

use ipnet::IpNet;
use serde::Serialize;

/// Integration tests serve fixture feeds/audio from a loopback HTTP server, which this guard
/// would otherwise (correctly) refuse. Only the `test-support` feature can open that hole, and
/// only for loopback. Never enabled in release builds.
#[cfg(feature = "test-support")]
static ALLOW_LOOPBACK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(feature = "test-support")]
pub fn allow_loopback_for_tests() {
    ALLOW_LOOPBACK.store(true, std::sync::atomic::Ordering::SeqCst);
}

#[inline]
fn loopback_allowed() -> bool {
    #[cfg(feature = "test-support")]
    {
        ALLOW_LOOPBACK.load(std::sync::atomic::Ordering::SeqCst)
    }
    #[cfg(not(feature = "test-support"))]
    {
        false
    }
}

/// What kind of address an IP is, as far as fetching from it goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AddressKind {
    Public,
    /// 127.0.0.0/8, ::1: the PinePods server itself.
    Loopback,
    /// 10/8, 172.16/12, 192.168/16.
    Private,
    /// 100.64.0.0/10: carrier-grade NAT, and Tailscale.
    Shared,
    /// 198.18.0.0/15.
    Benchmarking,
    /// fc00::/7.
    UniqueLocal,
    /// 169.254.0.0/16, fe80::/10: includes cloud metadata services.
    LinkLocal,
    /// 0.0.0.0/8, ::.
    Unspecified,
    Multicast,
    Documentation,
    /// Everything else that isn't routable on the internet.
    Reserved,
}

impl AddressKind {
    /// Whether an admin may trust addresses of this kind. Link-local is never trustable (cloud
    /// metadata lives there), nor are kinds nothing legitimate is served from.
    pub fn trustable(self) -> bool {
        matches!(
            self,
            AddressKind::Loopback | AddressKind::Private | AddressKind::Shared | AddressKind::Benchmarking | AddressKind::UniqueLocal
        )
    }
}

/// The blocks of non-public space an admin can trust part or all of.
pub fn trustable_blocks() -> &'static [(&'static str, AddressKind)] {
    &[
        ("10.0.0.0/8", AddressKind::Private),
        ("172.16.0.0/12", AddressKind::Private),
        ("192.168.0.0/16", AddressKind::Private),
        ("100.64.0.0/10", AddressKind::Shared),
        ("198.18.0.0/15", AddressKind::Benchmarking),
        ("127.0.0.0/8", AddressKind::Loopback),
        ("fc00::/7", AddressKind::UniqueLocal),
        ("::1/128", AddressKind::Loopback),
    ]
}

/// The IPv4 address an IPv6 address carries, for the forms that route to it: IPv4-mapped
/// (::ffff:a.b.c.d), NAT64 (64:ff9b::/96) and 6to4 (2002::/16).
fn embedded_v4(v6: Ipv6Addr) -> Option<Ipv4Addr> {
    // to_ipv4_mapped, not to_ipv4: the latter also maps ::1 to 0.0.0.1.
    if let Some(v4) = v6.to_ipv4_mapped() {
        return Some(v4);
    }
    let s = v6.segments();
    let o = v6.octets();
    if s[0] == 0x0064 && s[1] == 0xff9b && s[2..6] == [0, 0, 0, 0] {
        return Some(Ipv4Addr::new(o[12], o[13], o[14], o[15]));
    }
    if s[0] == 0x2002 {
        return Some(Ipv4Addr::new(o[2], o[3], o[4], o[5]));
    }
    None
}

/// The address checks run on: an IPv6 address carrying an IPv4 one is judged as that IPv4.
pub fn effective_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => embedded_v4(v6).map(IpAddr::V4).unwrap_or(ip),
        v4 => v4,
    }
}

fn kind_v4(v4: Ipv4Addr) -> AddressKind {
    let o = v4.octets();
    if o[0] == 0 {
        AddressKind::Unspecified
    } else if v4.is_loopback() {
        AddressKind::Loopback
    } else if v4.is_private() {
        AddressKind::Private
    } else if o[0] == 100 && (o[1] & 0xc0) == 64 {
        AddressKind::Shared
    } else if v4.is_link_local() {
        AddressKind::LinkLocal
    } else if o[0] == 198 && (o[1] & 0xfe) == 18 {
        AddressKind::Benchmarking
    } else if v4.is_documentation() {
        AddressKind::Documentation
    } else if v4.is_multicast() {
        AddressKind::Multicast
    } else if o[0] >= 240 || (o[0] == 192 && o[1] == 0 && o[2] == 0) {
        // 240.0.0.0/4 (incl. broadcast) and 192.0.0.0/24 protocol assignments.
        AddressKind::Reserved
    } else {
        AddressKind::Public
    }
}

fn kind_v6(v6: Ipv6Addr) -> AddressKind {
    let s = v6.segments();
    if v6.is_unspecified() {
        AddressKind::Unspecified
    } else if v6.is_loopback() {
        AddressKind::Loopback
    } else if (s[0] & 0xffc0) == 0xfe80 {
        AddressKind::LinkLocal
    } else if (s[0] & 0xfe00) == 0xfc00 {
        AddressKind::UniqueLocal
    } else if (s[0] & 0xff00) == 0xff00 {
        AddressKind::Multicast
    } else if s[0] == 0x2001 && s[1] == 0x0db8 {
        AddressKind::Documentation
    } else if (s[0] & 0xffc0) == 0xfec0 || s[0..6] == [0, 0, 0, 0, 0, 0] || (s[0] == 0x0064 && s[1] == 0xff9b) {
        // Deprecated site-local, IPv4-compatible (::a.b.c.d), local-use NAT64.
        AddressKind::Reserved
    } else {
        AddressKind::Public
    }
}

/// What kind of address `ip` is (IPv6 forms of an IPv4 address are judged as the IPv4).
pub fn address_kind(ip: IpAddr) -> AddressKind {
    match effective_ip(ip) {
        IpAddr::V4(v4) => kind_v4(v4),
        IpAddr::V6(v6) => kind_v6(v6),
    }
}

/// The trustable block `ip` falls in, e.g. "192.168.0.0/16".
pub fn block_of(ip: IpAddr) -> Option<&'static str> {
    let ip = effective_ip(ip);
    trustable_blocks()
        .iter()
        .find(|(block, _)| block.parse::<IpNet>().is_ok_and(|n| n.contains(&ip)))
        .map(|(block, _)| *block)
}

// ---------------------------------------------------------------------------------------------
// Trusted networks and host names
// ---------------------------------------------------------------------------------------------

/// One thing an admin trusts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustEntry {
    Network(IpNet),
    /// Exact host name.
    Host(String),
    /// `*.suffix`: any host name under the suffix (not the suffix itself). Stored without `*.`.
    HostSuffix(String),
}

impl TrustEntry {
    /// The stored form: "10.0.0.0/8", "nas.lan", "*.home.lan".
    pub fn value(&self) -> String {
        match self {
            TrustEntry::Network(n) => n.to_string(),
            TrustEntry::Host(h) => h.clone(),
            TrustEntry::HostSuffix(s) => format!("*.{s}"),
        }
    }

    fn matches_host(&self, host: &str) -> bool {
        match self {
            TrustEntry::Host(h) => h == host,
            TrustEntry::HostSuffix(s) => host.len() > s.len() + 1 && host.ends_with(s.as_str()) && host.as_bytes()[host.len() - s.len() - 1] == b'.',
            TrustEntry::Network(_) => false,
        }
    }
}

fn valid_host_name(h: &str) -> bool {
    h.len() <= 253
        && !h.is_empty()
        && h.split('.').all(|l| {
            !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
}

/// Why an entry can't be trusted; the web app words these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EntryError {
    Empty,
    /// Neither a network, an address nor a host name.
    Invalid,
    /// Public addresses are always allowed already.
    Public,
    /// Link-local and the like: never trustable.
    NotTrustable,
    /// Straddles two kinds of space (e.g. 0.0.0.0/0).
    TooWide,
}

/// Read what an admin typed: a network ("10.0.0.0/8"), an address ("192.168.1.20", made a /32 or
/// /128), a host name ("nas.lan"), a wildcard ("*.home.lan"), or a URL or host:port, of which the
/// host is used.
pub fn parse_entry(raw: &str) -> Result<TrustEntry, EntryError> {
    let mut v = raw.trim().to_ascii_lowercase();
    if v.is_empty() {
        return Err(EntryError::Empty);
    }
    if v.contains("://") {
        let url = url::Url::parse(&v).map_err(|_| EntryError::Invalid)?;
        v = url.host_str().ok_or(EntryError::Invalid)?.trim_start_matches('[').trim_end_matches(']').to_string();
    }
    // "[v6]:port" / "[v6]" / "host:port" (but not a bare IPv6 address).
    if let Some(rest) = v.strip_prefix('[') {
        v = rest.split(']').next().unwrap_or_default().to_string();
    } else if v.matches(':').count() == 1 && !v.contains('/') {
        v = v.split(':').next().unwrap_or_default().to_string();
    }
    let v = v.trim_end_matches('.');

    let net = if let Ok(n) = v.parse::<IpNet>() {
        Some(n.trunc())
    } else if let Ok(ip) = v.parse::<IpAddr>() {
        Some(IpNet::from(ip))
    } else {
        None
    };
    if let Some(net) = net {
        // Judge IPv6 forms of IPv4 addresses as the IPv4 they carry.
        let net = match (net, effective_ip(net.network())) {
            (IpNet::V6(n6), IpAddr::V4(v4)) if n6.prefix_len() >= 96 => {
                IpNet::new(IpAddr::V4(v4), n6.prefix_len() - 96).map_err(|_| EntryError::Invalid)?.trunc()
            }
            _ => net,
        };
        return check_network(net).map(TrustEntry::Network);
    }

    if let Some(suffix) = v.strip_prefix("*.") {
        return if valid_host_name(suffix) { Ok(TrustEntry::HostSuffix(suffix.to_string())) } else { Err(EntryError::Invalid) };
    }
    if valid_host_name(v) {
        Ok(TrustEntry::Host(v.to_string()))
    } else {
        Err(EntryError::Invalid)
    }
}

/// A network can be trusted only when it lies inside one trustable block.
fn check_network(net: IpNet) -> Result<IpNet, EntryError> {
    let inside = trustable_blocks()
        .iter()
        .filter_map(|(b, _)| b.parse::<IpNet>().ok())
        .any(|block| block.contains(&net));
    if inside {
        return Ok(net);
    }
    let first = address_kind(net.network());
    let last = address_kind(net.broadcast());
    if first != last {
        Err(EntryError::TooWide)
    } else if first == AddressKind::Public {
        Err(EntryError::Public)
    } else if first.trustable() {
        // Trustable kind but wider than its block, e.g. 10.0.0.0/7.
        Err(EntryError::TooWide)
    } else {
        Err(EntryError::NotTrustable)
    }
}

#[derive(Debug, Default)]
struct TrustList {
    entries: Vec<TrustEntry>,
}

static TRUST: LazyLock<RwLock<Arc<TrustList>>> = LazyLock::new(|| RwLock::new(Arc::new(TrustList::default())));

fn trust_list() -> Arc<TrustList> {
    TRUST.read().map(|t| t.clone()).unwrap_or_default()
}

/// Replace what's trusted (loaded from TrustedNetworks).
pub fn set_trusted(entries: Vec<TrustEntry>) {
    if let Ok(mut t) = TRUST.write() {
        *t = Arc::new(TrustList { entries });
    }
}

/// How the guard treats one address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Public,
    /// Non-public, allowed by a trusted network or host name.
    Trusted,
    /// Non-public and not trusted; trusting it would allow it.
    Blocked,
    /// Never allowed, whatever is trusted.
    Never,
}

/// The guard's decision for `ip` reached under `host` (None for IP-literal URLs), and the entry
/// that allowed it.
fn judge(host: Option<&str>, ip: IpAddr, list: &TrustList) -> (Verdict, Option<String>) {
    let kind = address_kind(ip);
    if kind == AddressKind::Public {
        return (Verdict::Public, None);
    }
    if kind == AddressKind::Loopback && loopback_allowed() {
        return (Verdict::Trusted, None);
    }
    if !kind.trustable() {
        return (Verdict::Never, None);
    }
    let ip = effective_ip(ip);
    let host = host.map(|h| h.trim_end_matches('.').to_ascii_lowercase());
    for entry in &list.entries {
        let hit = match entry {
            TrustEntry::Network(n) => n.contains(&ip),
            _ => host.as_deref().is_some_and(|h| entry.matches_host(h)),
        };
        if hit {
            return (Verdict::Trusted, Some(entry.value()));
        }
    }
    (Verdict::Blocked, None)
}

fn allowed(host: Option<&str>, ip: IpAddr, list: &TrustList) -> bool {
    matches!(judge(host, ip, list).0, Verdict::Public | Verdict::Trusted)
}

fn refusal(host: Option<&str>, ip: IpAddr) -> String {
    let kind = address_kind(ip);
    let what = match host {
        Some(h) => format!("host '{h}' resolves to {ip}"),
        None => format!("destination {ip}"),
    };
    if kind.trustable() {
        format!("{what}, a private/reserved address not in this server's trusted networks")
    } else {
        format!("{what}, a private/reserved address that can't be fetched from")
    }
}

fn split_host(raw_url: &str) -> Result<(url::Url, String), String> {
    let parsed = url::Url::parse(raw_url).map_err(|e| format!("invalid URL: {}", e))?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => return Err(format!("scheme '{}' not allowed (only http/https)", other)),
    }
    let host = parsed.host_str().ok_or_else(|| "URL has no host".to_string())?;
    // host_str() wraps IPv6 literals in brackets.
    let host = host.trim_start_matches('[').trim_end_matches(']').to_string();
    Ok((parsed, host))
}

/// Validate a URL before any server-side fetch.
///
/// Ok only if the scheme is http/https and every address the host resolves to is public or
/// trusted. Resolution failure or any refused address yields Err with a short reason.
pub fn ensure_safe_public_url(raw_url: &str) -> Result<(), String> {
    let (parsed, host) = split_host(raw_url)?;
    let list = trust_list();

    if let Ok(ip) = host.parse::<IpAddr>() {
        return if allowed(None, ip, &list) { Ok(()) } else { Err(refusal(None, ip)) };
    }

    let port = parsed.port_or_known_default().unwrap_or(80);
    let addrs: Vec<IpAddr> = (host.as_str(), port)
        .to_socket_addrs()
        .map_err(|e| format!("could not resolve host '{}': {}", host, e))?
        .map(|sa| sa.ip())
        .collect();
    if addrs.is_empty() {
        return Err(format!("host '{}' resolved to no addresses", host));
    }
    for ip in addrs {
        if !allowed(Some(&host), ip, &list) {
            return Err(refusal(Some(&host), ip));
        }
    }
    Ok(())
}

/// Async wrapper: DNS resolution is blocking, so run the check off the async executor.
pub async fn ensure_safe_public_url_async(raw_url: &str) -> Result<(), String> {
    let owned = raw_url.to_string();
    tokio::task::spawn_blocking(move || ensure_safe_public_url(&owned))
        .await
        .map_err(|e| format!("URL guard task failed: {}", e))?
}

/// One address a checked URL resolved to.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct AddressReport {
    pub ip: String,
    pub kind: AddressKind,
    /// The trustable block it's in, e.g. "192.168.0.0/16".
    pub block: Option<String>,
    pub verdict: Verdict,
    /// The trusted entry that allows it.
    pub trusted_by: Option<String>,
}

/// What the guard would do with a URL, without fetching it.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct UrlReport {
    pub host: Option<String>,
    pub allowed: bool,
    /// Why it couldn't be checked: bad URL or scheme, or the name doesn't resolve.
    pub error: Option<String>,
    pub addresses: Vec<AddressReport>,
}

/// Explain what the guard does with `raw` (a URL, or a bare host name or address).
pub async fn explain(raw: &str) -> UrlReport {
    let raw = raw.trim();
    let url = if raw.contains("://") { raw.to_string() } else { format!("http://{raw}") };
    let (parsed, host) = match split_host(&url) {
        Ok(v) => v,
        Err(e) => return UrlReport { host: None, allowed: false, error: Some(e), addresses: vec![] },
    };
    let literal = host.parse::<IpAddr>().ok();
    let ips: Result<Vec<IpAddr>, String> = match literal {
        Some(ip) => Ok(vec![ip]),
        None => {
            let port = parsed.port_or_known_default().unwrap_or(80);
            match tokio::net::lookup_host((host.as_str(), port)).await {
                Ok(a) => {
                    let mut ips: Vec<IpAddr> = a.map(|sa| sa.ip()).collect();
                    ips.dedup();
                    Ok(ips)
                }
                Err(e) => Err(format!("could not resolve host '{host}': {e}")),
            }
        }
    };
    let ips = match ips {
        Ok(ips) if !ips.is_empty() => ips,
        Ok(_) => return UrlReport { host: Some(host.clone()), allowed: false, error: Some(format!("host '{host}' resolved to no addresses")), addresses: vec![] },
        Err(e) => return UrlReport { host: Some(host), allowed: false, error: Some(e), addresses: vec![] },
    };
    let list = trust_list();
    let name = if literal.is_some() { None } else { Some(host.as_str()) };
    let addresses: Vec<AddressReport> = ips
        .into_iter()
        .map(|ip| {
            let (verdict, trusted_by) = judge(name, ip, &list);
            AddressReport { ip: ip.to_string(), kind: address_kind(ip), block: block_of(ip).map(str::to_string), verdict, trusted_by }
        })
        .collect();
    let allowed = addresses.iter().all(|a| matches!(a.verdict, Verdict::Public | Verdict::Trusted));
    UrlReport { host: Some(host), allowed, error: None, addresses }
}

// ---------------------------------------------------------------------------------------------
// Guarded HTTP clients
// ---------------------------------------------------------------------------------------------

/// Resolves host names for guarded clients and drops every address the guard refuses, so the
/// connection only ever goes to an address that was checked.
struct GuardedResolver;

impl reqwest::dns::Resolve for GuardedResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(resolve_guarded(name.as_str().to_string()))
    }
}

async fn resolve_guarded(host: String) -> Result<reqwest::dns::Addrs, Box<dyn std::error::Error + Send + Sync>> {
    let found: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
    let list = trust_list();
    let mut refused = None;
    let ok: Vec<SocketAddr> = found
        .into_iter()
        .filter(|sa| {
            let keep = allowed(Some(&host), sa.ip(), &list);
            if !keep {
                refused = Some(sa.ip());
            }
            keep
        })
        .collect();
    if ok.is_empty() {
        let reason = match refused {
            Some(ip) => refusal(Some(&host), ip),
            None => format!("host '{host}' resolved to no addresses"),
        };
        return Err(reason.into());
    }
    Ok(Box::new(ok.into_iter()))
}

/// Open a TCP connection to the host of an http/https URL, only ever to an address the guard
/// allows. For clients other than reqwest (WebSockets), which would otherwise look the name up
/// again after the up-front check.
pub async fn guarded_connect(raw_url: &str) -> Result<tokio::net::TcpStream, String> {
    let (parsed, host) = split_host(raw_url)?;
    let port = parsed.port_or_known_default().unwrap_or(80);
    let addrs: Vec<SocketAddr> = match host.parse::<IpAddr>() {
        Ok(ip) if allowed(None, ip, &trust_list()) => vec![SocketAddr::new(ip, port)],
        Ok(ip) => return Err(refusal(None, ip)),
        Err(_) => resolve_guarded(host)
            .await
            .map_err(|e| e.to_string())?
            .map(|sa| SocketAddr::new(sa.ip(), port))
            .collect(),
    };
    tokio::net::TcpStream::connect(addrs.as_slice()).await.map_err(|e| e.to_string())
}

/// Redirects: scheme and IP-literal hosts are checked here; host names are checked by the
/// resolver when the hop connects. Caps at 10 hops.
fn guarded_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 10 {
            return attempt.stop();
        }
        let url = attempt.url();
        if !matches!(url.scheme(), "http" | "https") {
            return attempt.stop();
        }
        let literal = match url.host() {
            Some(url::Host::Ipv4(ip)) => Some(IpAddr::V4(ip)),
            Some(url::Host::Ipv6(ip)) => Some(IpAddr::V6(ip)),
            _ => None,
        };
        match literal {
            Some(ip) if !allowed(None, ip, &trust_list()) => attempt.stop(),
            _ => attempt.follow(),
        }
    })
}

/// A client builder for fetching any URL that came from a user or a feed. Pair it with an
/// up-front `ensure_safe_public_url_async` on the initial URL for a clear error and for
/// IP-literal hosts.
pub fn guarded_client() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .redirect(guarded_redirect_policy())
        // Behind an HTTP(S)_PROXY the proxy resolves the target, so only the up-front check applies.
        .dns_resolver(GuardedResolver)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn guarded_connect_judges_the_address_it_connects_to() {
        // Something is listening, so only the guard keeps the connection from opening.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        for host in ["127.0.0.1", "localhost"] {
            let refused = guarded_connect(&format!("http://{host}:{port}")).await.unwrap_err();
            assert!(refused.contains("trusted networks"), "{host}: {refused}");
        }
        assert!(guarded_connect("ws://127.0.0.1/").await.is_err(), "http and https only");
    }

    #[test]
    fn blocks_loopback_and_metadata_and_private() {
        for u in [
            "http://127.0.0.1:8040/api/pinepods_check",
            "http://169.254.169.254/latest/meta-data/",
            "http://[::ffff:169.254.169.254]/",
            "http://[64:ff9b::a9fe:a9fe]/",
            "http://[2002:a9fe:a9fe::1]/",
            "http://10.0.0.5/",
            "http://192.168.1.1/",
            "http://0.1.2.3/",
            "http://[::1]/",
            "http://100.64.0.1/",
            "http://100.127.255.254/",
            "http://198.18.0.1/",
            "http://198.19.255.255/",
            "http://224.0.0.1/",
            "http://[::ffff:100.100.100.100]/",
            "gopher://127.0.0.1/",
            "file:///etc/passwd",
        ] {
            assert!(ensure_safe_public_url(u).is_err(), "should block {}", u);
        }
    }

    #[test]
    fn allows_public_literal() {
        assert!(ensure_safe_public_url("http://93.184.216.34/audio.mp3").is_ok());
        // Just outside the shared and benchmarking ranges.
        assert!(ensure_safe_public_url("http://100.128.0.1/").is_ok());
        assert!(ensure_safe_public_url("http://198.20.0.1/").is_ok());
    }

    #[test]
    fn parses_entries() {
        use TrustEntry::*;
        let net = |s: &str| Network(s.parse().unwrap());
        assert_eq!(parse_entry("10.0.0.0/8"), Ok(net("10.0.0.0/8")));
        assert_eq!(parse_entry(" 192.168.1.77/24 "), Ok(net("192.168.1.0/24")));
        assert_eq!(parse_entry("100.101.102.103"), Ok(net("100.101.102.103/32")));
        assert_eq!(parse_entry("http://100.101.102.103:13378/feed.xml"), Ok(net("100.101.102.103/32")));
        assert_eq!(parse_entry("[fd12::1]:8080"), Ok(net("fd12::1/128")));
        assert_eq!(parse_entry("::ffff:192.168.1.5"), Ok(net("192.168.1.5/32")));
        assert_eq!(parse_entry("NAS.lan."), Ok(Host("nas.lan".into())));
        assert_eq!(parse_entry("nas.lan:8443"), Ok(Host("nas.lan".into())));
        assert_eq!(parse_entry("https://feeds.home.lan/x"), Ok(Host("feeds.home.lan".into())));
        assert_eq!(parse_entry("*.home.lan"), Ok(HostSuffix("home.lan".into())));

        assert_eq!(parse_entry(""), Err(EntryError::Empty));
        assert_eq!(parse_entry("not a host"), Err(EntryError::Invalid));
        assert_eq!(parse_entry("8.8.8.8"), Err(EntryError::Public));
        assert_eq!(parse_entry("169.254.169.254"), Err(EntryError::NotTrustable));
        assert_eq!(parse_entry("fe80::/10"), Err(EntryError::NotTrustable));
        assert_eq!(parse_entry("0.0.0.0/0"), Err(EntryError::TooWide));
        assert_eq!(parse_entry("10.0.0.0/7"), Err(EntryError::TooWide));
    }

    #[test]
    fn trust_decides() {
        let list = TrustList {
            entries: vec![
                parse_entry("192.168.1.0/24").unwrap(),
                parse_entry("100.64.0.0/10").unwrap(),
                parse_entry("nas.lan").unwrap(),
                parse_entry("*.home.lan").unwrap(),
            ],
        };
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert!(allowed(None, ip("192.168.1.20"), &list));
        assert!(allowed(None, ip("::ffff:192.168.1.20"), &list));
        assert!(!allowed(None, ip("192.168.2.20"), &list));
        assert!(allowed(None, ip("100.100.1.1"), &list));
        assert!(allowed(Some("nas.lan"), ip("172.18.0.4"), &list));
        assert!(allowed(Some("music.home.lan"), ip("10.1.1.1"), &list));
        assert!(!allowed(Some("home.lan"), ip("10.1.1.1"), &list));
        assert!(!allowed(Some("evilhome.lan"), ip("10.1.1.1"), &list));
        // A trusted name still can't reach link-local.
        assert!(!allowed(Some("nas.lan"), ip("169.254.169.254"), &list));
        assert_eq!(judge(Some("nas.lan"), ip("10.0.0.1"), &list), (Verdict::Trusted, Some("nas.lan".into())));
    }

    #[tokio::test]
    async fn a_redirect_to_an_internal_host_name_is_not_followed() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 1024];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let reply = if String::from_utf8_lossy(&buf[..n]).starts_with("GET /secret") {
                    "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nsecret".to_string()
                } else {
                    format!("HTTP/1.1 302 Found\r\nLocation: http://localhost:{port}/secret\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                };
                let _ = sock.write_all(reply.as_bytes()).await;
            }
        });

        // The first hop is an IP literal the caller would have checked; only the redirect is tested.
        let client = guarded_client().build().unwrap();
        let err = client.get(format!("http://127.0.0.1:{port}/r")).send().await.unwrap_err();
        assert!(err.is_connect() || err.is_redirect(), "{err:?}");
    }
}
