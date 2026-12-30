//! What a device plays for an episode, and from where.
//!
//! A Cast device gets the public address from the feed when there's nothing private about it.
//! Everything else goes through this server: downloads, private feeds, and all of UPnP, whose
//! renderers often can't do HTTPS or redirects. Such a link carries a random key that opens that
//! one episode, only while the device's session lasts.

use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use std::path::PathBuf;

use socket2::SockRef;
use tokio::net::TcpListener;

use super::db::{self, Kind};
use super::driver::clean_text;
use crate::error::AppResult;
use crate::services::{ad_detection, feed_privacy, http, url_guard};
use crate::AppState;

#[derive(Clone, Debug)]
pub enum Origin {
    File(PathBuf),
    /// Fetched by this server and passed on.
    Remote { url: String, login: Option<(String, String)> },
}

/// A part to jump over, in seconds.
#[derive(Clone, Debug, PartialEq, serde::Serialize, utoipa::ToSchema)]
#[schema(as = PlaybackSkip)]
pub struct Skip {
    pub start: f64,
    pub end: f64,
    /// An ad, rather than silence or another part the user skips.
    pub ad: bool,
}

/// An episode with everything needed to play it for a user.
#[derive(Clone, Debug)]
pub struct Item {
    pub episode_id: i32,
    pub is_youtube: bool,
    pub podcast_id: i32,
    pub title: String,
    pub podcast: String,
    /// For the apps.
    pub artwork: String,
    /// For the device: only from a public feed.
    pub device_artwork: Option<String>,
    pub duration: f64,
    /// Where the user left off.
    pub left_off: f64,
    /// Where to start: there, but not within the start they skip.
    pub resume: f64,
    pub start_skip: f64,
    pub end_skip: f64,
    pub speed: f64,
    pub video: bool,
    /// Play a video's sound only.
    pub sound_only: bool,
    pub origin: Origin,
    /// Safe to hand to the device as it is.
    pub public: bool,
    pub content_type: &'static str,
    pub skips: Vec<Skip>,
    /// Ad times are from this copy's length; `None` when they're exact or there are none.
    pub ads_from_length: Option<f64>,
}

/// The type for an address or file name.
pub fn content_type(name: &str, video: bool) -> &'static str {
    let path = url::Url::parse(name).map(|u| u.path().to_string()).unwrap_or_else(|_| name.to_string());
    match path.rsplit('.').next().unwrap_or_default().to_ascii_lowercase().as_str() {
        "m3u8" => "application/x-mpegurl",
        "mp4" | "m4v" | "mov" if video => "video/mp4",
        "webm" if video => "video/webm",
        "m4a" | "m4b" | "mp4" | "m4v" => "audio/mp4",
        "aac" => "audio/aac",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        _ if video => "video/mp4",
        _ => "audio/mpeg",
    }
}

/// A file name ending for a content type; some renderers go by it.
fn extension(content_type: &str) -> &'static str {
    match content_type {
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "audio/mp4" => "m4a",
        "audio/aac" => "aac",
        "audio/ogg" => "ogg",
        "audio/flac" => "flac",
        "audio/wav" => "wav",
        _ => "mp3",
    }
}

/// Look up an episode for a user. `Err` inside is the code the apps translate.
pub async fn resolve(state: &AppState, user_id: i32, episode_id: i32, is_youtube: bool, screen: bool) -> AppResult<Result<Item, &'static str>> {
    let db = &state.db_pool;
    if episode_id <= 0 || !db.episode_belongs_to_user(episode_id, user_id, is_youtube).await? {
        return Ok(Err("not_found"));
    }
    let meta = db.get_episode_metadata(episode_id, user_id, false, is_youtube).await?;
    let text = |k: &str| meta[k].as_str().unwrap_or_default().to_string();
    let podcast_id = meta["podcastid"].as_i64().unwrap_or_default() as i32;
    let url = text("episodeurl");
    let (speed, start_skip, end_skip, _, audio_only) = db.get_play_episode_details(user_id, podcast_id, is_youtube).await?;
    let (feed_url, username, password) = db::feed_login(db, podcast_id).await?;
    let public_feed = !is_youtube && !feed_privacy::is_private_feed(&feed_url, username.as_deref(), password.as_deref());

    let is_video = !is_youtube && db.episode_is_video(episode_id).await?;
    let file = if is_youtube { db.get_youtube_video_location(episode_id, user_id).await? } else { db.get_download_location(episode_id, user_id).await? };
    let mut sound_only = false;
    let origin = match (file, url.strip_prefix("local://")) {
        (Some(file), _) => {
            sound_only = is_video && (audio_only || !screen);
            Origin::File(PathBuf::from(file))
        }
        (None, Some(path)) => match crate::handlers::local_podcast::validate_local_media_path(path) {
            Ok(file) => {
                sound_only = is_video && (audio_only || !screen);
                Origin::File(file)
            }
            Err(_) => return Ok(Err("unplayable")),
        },
        (None, None) if is_youtube => return Ok(Err("not_downloaded")),
        // Some feeds have posts without audio.
        (None, None) if !url.starts_with("http") => return Ok(Err("unplayable")),
        (None, None) => {
            let login = http::feed_credentials_for(&url, &feed_url, username.as_deref(), password.as_deref()).map(|(u, p)| (u.to_string(), p.to_string()));
            Origin::Remote { url: url.clone(), login }
        }
    };
    let video = is_video && screen && !sound_only && !audio_only;
    let public = match &origin {
        Origin::Remote { url, .. } => public_feed && is_public_address(url).await,
        Origin::File(_) => false,
    };
    let content_type = match &origin {
        _ if is_youtube => "audio/mpeg",
        _ if sound_only => "audio/mp4",
        // Downloads are all called .mp3; the feed's address has the real ending.
        Origin::File(_) if !url.starts_with("local://") => content_type(&url, video),
        Origin::File(path) => content_type(&path.to_string_lossy(), video),
        Origin::Remote { url, .. } => content_type(url, video),
    };

    let duration = meta["episodeduration"].as_f64().unwrap_or_default().max(0.0);
    let left_off = meta["listenduration"].as_f64().unwrap_or_default().max(0.0);
    let at_end = duration > 0.0 && left_off >= duration - 2.0;
    let start_skip = f64::from(start_skip.max(0));
    let artwork = Some(text("episodeartwork")).filter(|a| !a.is_empty()).unwrap_or_else(|| text("artworkurl"));
    let (skips, ads_from_length) = skips(state, user_id, episode_id, is_youtube).await;
    Ok(Ok(Item {
        episode_id,
        is_youtube,
        podcast_id,
        title: clean_text(&text("episodetitle"), 300),
        podcast: clean_text(&text("podcastname"), 300),
        device_artwork: (public_feed && artwork.starts_with("http")).then(|| artwork.clone()),
        artwork,
        duration,
        left_off,
        resume: if at_end { 0.0 } else { left_off }.max(start_skip),
        start_skip,
        end_skip: f64::from(end_skip.max(0)),
        speed: if speed > 0.0 { speed } else { 1.0 },
        video,
        sound_only,
        origin,
        public,
        content_type,
        skips,
        ads_from_length,
    }))
}

/// Whether anyone could fetch `url`: no login in it, and nothing on a private network.
pub(crate) async fn is_public_address(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else { return false };
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    let report = url_guard::explain(url).await;
    report.allowed && report.addresses.iter().all(|a| a.verdict == url_guard::Verdict::Public)
}

async fn skips(state: &AppState, user_id: i32, episode_id: i32, is_youtube: bool) -> (Vec<Skip>, Option<f64>) {
    use crate::services::sponsorblock;
    let db = &state.db_pool;
    let segments = if is_youtube {
        sponsorblock::video_segments(db, user_id, episode_id, sponsorblock::available(&state.config)).await.unwrap_or_default()
    } else {
        let media = crate::services::media::MediaRef::Episode(episode_id);
        ad_detection::get_episode_skip_segments_for_user(db, user_id, media).await.unwrap_or_default()
    };
    let skips: Vec<Skip> = segments
        .into_iter()
        .filter(|s| s.end_time > s.start_time)
        .filter(|s| s.kind != ad_detection::KIND_AD || matches!(s.status.as_deref(), Some("active" | "confirmed")))
        .map(|s| Skip { start: s.start_time, end: s.end_time, ad: s.kind == ad_detection::KIND_AD })
        .fold(Vec::new(), |mut skips, skip| {
            // AI and SponsorBlock can both know an ad: one jump.
            match skips.last_mut() {
                Some(last) if last.ad && skip.ad && skip.start <= last.end + 0.5 => last.end = last.end.max(skip.end),
                _ => skips.push(skip),
            }
            skips
        });
    let mut from_length = None;
    if !is_youtube && skips.iter().any(|s| s.ad) {
        let audio = ad_detection::ad_audio_match(db, user_id, episode_id).await;
        if audio.download != "match" {
            from_length = audio.analyzed.and_then(|a| a.duration).filter(|d| *d > 0.0);
        }
    }
    (skips, from_length)
}

impl Item {
    /// Whether ad times apply to a copy this long: ads put in per listener sit elsewhere in
    /// another copy, which usually has another length.
    pub fn ads_fit(&self, duration: f64) -> bool {
        self.ads_from_length.is_none_or(|expected| duration > 0.0 && (duration - expected).abs() <= (expected * 0.003).max(2.0))
    }

    /// The feed's own address for it, when anyone may have that.
    pub fn own_address(&self) -> Option<&str> {
        match &self.origin {
            Origin::Remote { url, .. } if self.public => Some(url),
            _ => None,
        }
    }

    /// The last part of a link through this server, or why it can't go through one.
    pub fn link_name(&self, stem: impl std::fmt::Display) -> Result<String, &'static str> {
        if self.content_type == "application/x-mpegurl" {
            // A playlist's parts can't go through one link.
            return Err("unplayable");
        }
        Ok(format!("{stem}.{}", extension(self.content_type)))
    }

    /// The address to hand the device, or why there's none.
    pub fn address(&self, kind: Kind, server: Option<&str>, key: &str) -> Result<String, &'static str> {
        if let (Kind::Cast, Some(url)) = (kind, self.own_address()) {
            return Ok(url.to_string());
        }
        let name = self.link_name(self.episode_id)?;
        let server = server.ok_or("no_server_address")?;
        Ok(format!("{server}/api/data/cast/media/{name}?token={key}"))
    }

    /// Artwork the device can load.
    pub fn art_for_device(&self, server: Option<&str>) -> Option<String> {
        if self.artwork.starts_with("/api/local-media/_artwork/") {
            return Some(format!("{}{}", server?, self.artwork));
        }
        self.device_artwork.clone()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Listening {
    pub v4: Option<SocketAddrV4>,
    pub v6: Option<SocketAddrV6>,
}

impl Listening {
    pub fn on(listener: &TcpListener) -> io::Result<Self> {
        Ok(match listener.local_addr()? {
            SocketAddr::V4(v4) => Self { v4: Some(v4), v6: None },
            SocketAddr::V6(v6) => match v6.ip().to_ipv4_mapped() {
                Some(ip) => Self { v4: Some(SocketAddrV4::new(ip, v6.port())), v6: None },
                None if v6.ip().is_unspecified() && !SockRef::from(listener).only_v6()? => {
                    Self { v4: Some(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, v6.port())), v6: Some(v6) }
                }
                None => Self { v4: None, v6: Some(v6) },
            },
        })
    }

    fn towards(&self, device: IpAddr) -> Option<SocketAddr> {
        match device {
            IpAddr::V4(_) => self.v4.map(SocketAddr::V4),
            IpAddr::V6(_) => self.v6.map(SocketAddr::V6),
        }
    }
}

/// Where `device` reaches this server: what the admin set, else where `server` listens for the
/// device's kind of address, on this server's address on the way to the device when that's all of
/// them. `None` when that's a container's own address or loopback, which nothing outside can reach.
pub async fn server_address(set: Option<&str>, server: Listening, device: IpAddr) -> Option<String> {
    if let Some(url) = set {
        return Some(url.trim_end_matches('/').to_string());
    }
    let device = device.to_canonical();
    let server = server.towards(device)?;
    let local = match server.ip() {
        ip if ip.is_unspecified() => local_address(device).await?,
        ip => ip,
    };
    if (in_container() && is_bridge(local) && !same_network(local, device)) || (local.is_loopback() && !device.is_loopback()) {
        return None;
    }
    Some(format!("http://{}", SocketAddr::new(local, server.port())))
}

async fn local_address(towards: IpAddr) -> Option<IpAddr> {
    let any: IpAddr = if towards.is_ipv4() { std::net::Ipv4Addr::UNSPECIFIED.into() } else { std::net::Ipv6Addr::UNSPECIFIED.into() };
    // Connecting a UDP socket only picks a route; nothing is sent.
    let socket = tokio::net::UdpSocket::bind((any, 0)).await.ok()?;
    socket.connect((towards, 9)).await.ok()?;
    Some(socket.local_addr().ok()?.ip())
}

pub fn in_container() -> bool {
    std::path::Path::new("/.dockerenv").exists() || std::path::Path::new("/run/.containerenv").exists()
}

/// The ranges Docker and Podman number their bridges from.
fn is_bridge(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V4(v4) if (v4.octets()[0] == 172 && (16..32).contains(&v4.octets()[1])) || v4.octets()[..2] == [10, 88])
}

fn same_network(a: IpAddr, b: IpAddr) -> bool {
    matches!((a, b), (IpAddr::V4(a), IpAddr::V4(b)) if a.octets()[..2] == b.octets()[..2])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_follow_the_ending() {
        assert_eq!(content_type("https://x.example/a/b.MP3?dest=1.mp4", false), "audio/mpeg");
        assert_eq!(content_type("https://x.example/b.m4a", false), "audio/mp4");
        assert_eq!(content_type("https://x.example/b.mp4", true), "video/mp4");
        assert_eq!(content_type("https://x.example/b.mp4", false), "audio/mp4");
        assert_eq!(content_type("https://x.example/play/123", false), "audio/mpeg");
        assert_eq!(content_type("/opt/pinepods/local-media/a.flac", false), "audio/flac");
    }

    #[tokio::test]
    async fn the_admins_address_wins() {
        let ip = "127.0.0.1".parse().unwrap();
        let any = Listening { v4: Some(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 8040)), v6: None };
        assert_eq!(server_address(Some("http://10.0.0.2:8040/"), Listening::default(), ip).await.as_deref(), Some("http://10.0.0.2:8040"));
        assert_eq!(server_address(None, any, ip).await.as_deref(), Some("http://127.0.0.1:8040"));
    }

    #[tokio::test]
    async fn the_address_listened_on_is_handed_out() {
        let tv = "192.168.1.20".parse().unwrap();
        let on = |addr: &str| Listening { v4: addr.parse().ok(), v6: None };
        assert_eq!(server_address(None, on("192.168.1.5:9000"), tv).await.as_deref(), Some("http://192.168.1.5:9000"));
        assert_eq!(server_address(None, on("127.0.0.1:9000"), tv).await, None);
        assert_eq!(server_address(None, Listening::default(), tv).await, None);
    }

    #[tokio::test]
    async fn a_device_is_handed_an_address_of_its_own_kind() {
        let (tv4, tv6): (IpAddr, IpAddr) = ("192.168.1.20".parse().unwrap(), "2001:db8::20".parse().unwrap());
        let v4 = Listening { v4: "192.168.1.5:9000".parse().ok(), v6: None };
        let v6 = Listening { v4: None, v6: "[2001:db8::5]:9000".parse().ok() };
        assert_eq!(server_address(None, v4, tv6).await, None);
        assert_eq!(server_address(None, v6, tv4).await, None);
        assert_eq!(server_address(None, v6, tv6).await.as_deref(), Some("http://[2001:db8::5]:9000"));
        assert_eq!(server_address(None, v4, "::ffff:192.168.1.20".parse().unwrap()).await.as_deref(), Some("http://192.168.1.5:9000"));
    }

    fn listening_on(addr: &str, only_v6: bool) -> Listening {
        let addr: SocketAddr = addr.parse().unwrap();
        let socket = socket2::Socket::new(socket2::Domain::for_address(addr), socket2::Type::STREAM, None).unwrap();
        if addr.is_ipv6() {
            socket.set_only_v6(only_v6).unwrap();
        }
        socket.bind(&addr.into()).unwrap();
        socket.listen(1).unwrap();
        socket.set_nonblocking(true).unwrap();
        Listening::on(&TcpListener::from_std(socket.into()).unwrap()).unwrap()
    }

    #[tokio::test]
    async fn what_a_socket_listens_on() {
        let kinds = |l: Listening| (l.v4.map(|a| *a.ip()), l.v6.map(|a| *a.ip()));
        let (any4, any6) = (Some(Ipv4Addr::UNSPECIFIED), Some(std::net::Ipv6Addr::UNSPECIFIED));
        assert_eq!(kinds(listening_on("0.0.0.0:0", false)), (any4, None));
        assert_eq!(kinds(listening_on("[::]:0", true)), (None, any6));
        assert_eq!(kinds(listening_on("[::]:0", false)), (any4, any6));
        assert_eq!(kinds(listening_on("[::ffff:127.0.0.1]:0", false)), (Some(Ipv4Addr::LOCALHOST), None));
    }

    fn item(origin: Origin, public: bool, content_type: &'static str) -> Item {
        Item {
            episode_id: 7,
            is_youtube: false,
            podcast_id: 1,
            title: String::new(),
            podcast: String::new(),
            artwork: String::new(),
            device_artwork: None,
            duration: 0.0,
            left_off: 0.0,
            resume: 0.0,
            start_skip: 0.0,
            end_skip: 0.0,
            speed: 1.0,
            video: false,
            sound_only: false,
            origin,
            public,
            content_type,
            skips: vec![],
            ads_from_length: None,
        }
    }

    #[test]
    fn only_public_addresses_leave_the_server() {
        let remote = || Origin::Remote { url: "https://cdn.example/a.mp3".into(), login: None };
        let (server, link) = (Some("http://10.0.0.2:8040"), "http://10.0.0.2:8040/api/data/cast/media/7.mp3?token=k");
        let public = item(remote(), true, "audio/mpeg");
        assert_eq!(public.own_address(), Some("https://cdn.example/a.mp3"));
        assert_eq!(public.address(Kind::Cast, None, "k").as_deref(), Ok("https://cdn.example/a.mp3"));
        assert_eq!(public.address(Kind::Upnp, server, "k").as_deref(), Ok(link));
        assert_eq!(public.address(Kind::Upnp, None, "k"), Err("no_server_address"));
        for private in [item(remote(), false, "audio/mpeg"), item(Origin::File("/downloads/a.mp3".into()), false, "audio/mpeg")] {
            assert_eq!(private.own_address(), None);
            assert_eq!(private.address(Kind::Cast, server, "k").as_deref(), Ok(link));
        }
    }

    #[test]
    fn a_playlist_of_parts_only_plays_from_its_own_address() {
        let stream = |public| item(Origin::Remote { url: "https://cdn.example/a.m3u8".into(), login: None }, public, "application/x-mpegurl");
        assert_eq!(stream(true).address(Kind::Cast, None, "k").as_deref(), Ok("https://cdn.example/a.m3u8"));
        assert_eq!(stream(true).address(Kind::Upnp, None, "k"), Err("unplayable"));
        assert_eq!(stream(false).address(Kind::Cast, Some("http://x"), "k"), Err("unplayable"));
    }

    #[test]
    fn container_bridges() {
        assert!(is_bridge("172.17.0.2".parse().unwrap()) && !is_bridge("172.32.0.2".parse().unwrap()) && !is_bridge("192.168.1.2".parse().unwrap()));
    }
}
