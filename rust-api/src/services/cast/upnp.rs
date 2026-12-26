//! UPnP/DLNA renderers: SOAP calls to the AVTransport and RenderingControl services named in
//! the device's description.
//!
//! Everything a renderer sends is untrusted. Requests go through the URL guard and never follow
//! a redirect, control addresses must be on the host the description came from, replies are
//! capped in size and time, and XML with a DOCTYPE (entity tricks) is refused.

use std::net::IpAddr;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use quick_xml::events::Event;
use url::Url;

use super::db::{Found, Kind};
use super::driver::*;
use crate::services::url_guard;

const TIMEOUT: Duration = Duration::from_secs(5);
const MAX_REPLY: usize = 256 * 1024;
const MAX_DEPTH: usize = 32;
const MAX_NODES: usize = 5000;
const VOLUME_EVERY: Duration = Duration::from_secs(5);
/// How long a renderer may take to start playing.
const START_TIMEOUT: Duration = Duration::from_secs(10);
/// How far before the place it was sent to a device may report to be.
const SEEK_SLACK: f64 = 5.0;
/// A renderer that stopped this close to the end played to the end.
const END_SLACK: f64 = 3.0;

const AV_TRANSPORT: &str = "urn:schemas-upnp-org:service:AVTransport:";
const RENDERING_CONTROL: &str = "urn:schemas-upnp-org:service:RenderingControl:";
const MEDIA_RENDERER: &str = "urn:schemas-upnp-org:device:MediaRenderer:";
/// Seekable by range, and served at the speed it's read.
pub const DLNA: &str = "DLNA.ORG_OP=01;DLNA.ORG_CI=0;DLNA.ORG_FLAGS=01700000000000000000000000000000";

static HTTP: LazyLock<reqwest::Client> = LazyLock::new(|| {
    url_guard::guarded_client()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .user_agent(crate::services::http::PINEPODS_USER_AGENT)
        .connect_timeout(TIMEOUT)
        .timeout(TIMEOUT)
        .build()
        .expect("renderer HTTP client")
});

// ---------------------------------------------------------------------------------------------
// XML
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Default, PartialEq)]
struct Node {
    /// Without its prefix.
    name: String,
    text: String,
    children: Vec<Node>,
}

impl Node {
    fn parse(xml: &str) -> Result<Node, String> {
        let mut reader = quick_xml::Reader::from_str(xml);
        // Plenty of devices don't escape the & in the name they were given.
        reader.config_mut().allow_dangling_amp = true;
        let mut open = vec![Node::default()];
        let mut nodes = 0;
        fn local(name: &str) -> String {
            name.rsplit(':').next().unwrap_or_default().to_string()
        }
        loop {
            match reader.read_event().map_err(|e| e.to_string())? {
                Event::DocType(_) => return Err("DOCTYPE isn't allowed".into()),
                Event::Start(e) => {
                    nodes += 1;
                    if open.len() > MAX_DEPTH || nodes > MAX_NODES {
                        return Err("too deep or too large".into());
                    }
                    open.push(Node { name: local(e.name().as_ref()), ..Default::default() });
                }
                Event::Empty(e) => {
                    nodes += 1;
                    if nodes > MAX_NODES {
                        return Err("too large".into());
                    }
                    open.last_mut().unwrap().children.push(Node { name: local(e.name().as_ref()), ..Default::default() });
                }
                Event::Text(t) => open.last_mut().unwrap().text.push_str(&t.xml10_content()),
                Event::GeneralRef(r) => {
                    // The five predefined entities and character references, nothing else.
                    let raw = format!("&{};", r.xml10_content());
                    let text = quick_xml::escape::unescape(&raw).map_err(|e| e.to_string())?;
                    open.last_mut().unwrap().text.push_str(&text);
                }
                Event::CData(c) => open.last_mut().unwrap().text.push_str(&c.into_inner()),
                Event::End(_) => {
                    let mut done = open.pop().unwrap();
                    done.text = done.text.trim().to_string();
                    open.last_mut().ok_or("unbalanced")?.children.push(done);
                }
                Event::Eof => break,
                _ => {}
            }
        }
        (open.len() == 1).then(|| open.pop().unwrap()).ok_or_else(|| "unbalanced".to_string())
    }

    fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name == name)
    }

    fn text_of(&self, name: &str) -> &str {
        self.child(name).map_or("", |c| c.text.as_str())
    }

    /// The first element called `name` at any depth.
    fn find(&self, name: &str) -> Option<&Node> {
        self.children.iter().find_map(|c| if c.name == name { Some(c) } else { c.find(name) })
    }

    fn all<'a>(&'a self, name: &str, out: &mut Vec<&'a Node>) {
        for c in &self.children {
            if c.name == name {
                out.push(c);
            }
            c.all(name, out);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------------------------

async fn send(request: reqwest::RequestBuilder) -> DriverResult<(u16, String)> {
    let offline = |e: reqwest::Error| DriverError::Offline(e.without_url().to_string());
    let mut response = request.send().await.map_err(offline)?;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(offline)? {
        if body.len() + chunk.len() > MAX_REPLY {
            return Err(DriverError::Refused("the reply is too large".into()));
        }
        body.extend_from_slice(&chunk);
    }
    Ok((response.status().as_u16(), String::from_utf8_lossy(&body).into_owned()))
}

async fn get(url: &Url) -> DriverResult<Node> {
    url_guard::ensure_safe_public_url_async(url.as_str()).await.map_err(DriverError::Refused)?;
    let (status, body) = send(HTTP.get(url.clone())).await?;
    if status != 200 {
        return Err(DriverError::Refused(format!("HTTP {status}")));
    }
    Node::parse(&body).map_err(DriverError::Refused)
}

// ---------------------------------------------------------------------------------------------
// Description
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
struct Service {
    kind: String,
    control: Url,
    scpd: Option<Url>,
}

#[derive(Debug, Clone, PartialEq)]
struct Description {
    udn: String,
    name: String,
    model: String,
    transport: Service,
    rendering: Option<Service>,
    connection_manager: Option<Service>,
}

fn describe(location: &Url, xml: &Node) -> Result<Description, String> {
    let root = xml.child("root").ok_or("not a device description")?;
    let base = match root.text_of("URLBase") {
        "" => location.clone(),
        b => Url::parse(b).map_err(|_| "bad URLBase")?,
    };
    let mut devices = Vec::new();
    root.all("device", &mut devices);
    let device = devices.into_iter().find(|d| d.text_of("deviceType").starts_with(MEDIA_RENDERER)).ok_or("not a media renderer")?;
    // Only on the host that was asked: a description can't point the server elsewhere.
    let on_device = |path: &str| -> Option<Url> {
        let url = base.join(path).ok()?;
        (matches!(url.scheme(), "http" | "https") && url.host() == location.host() && url.username().is_empty()).then_some(url)
    };
    let mut services = Vec::new();
    if let Some(list) = device.child("serviceList") {
        list.all("service", &mut services);
    }
    let service = |prefix: &str| -> Option<Service> {
        let s = services.iter().find(|s| s.text_of("serviceType").starts_with(prefix))?;
        Some(Service { kind: s.text_of("serviceType").to_string(), control: on_device(s.text_of("controlURL"))?, scpd: on_device(s.text_of("SCPDURL")) })
    };
    let udn = clean_text(device.text_of("UDN"), 160);
    Ok(Description {
        udn: if udn.is_empty() { format!("@{location}") } else { udn },
        name: clean_text(device.text_of("friendlyName"), 100),
        model: clean_text(device.text_of("modelName"), 100),
        transport: service(AV_TRANSPORT).ok_or("it has no AVTransport service on its own address")?,
        rendering: service(RENDERING_CONTROL),
        connection_manager: service("urn:schemas-upnp-org:service:ConnectionManager:"),
    })
}

/// The name a Cast device gives itself on its setup port.
pub async fn cast_name(host: &str) -> Option<(String, Option<String>)> {
    let url = format!("http://{host}:8008/setup/eureka_info?params=name,device_info");
    url_guard::ensure_safe_public_url_async(&url).await.ok()?;
    let (status, body) = send(HTTP.get(&url)).await.ok()?;
    let v: serde_json::Value = serde_json::from_str(&body).ok().filter(|_| status == 200)?;
    let name = clean_text(v["name"].as_str()?, 100);
    let model = v["device_info"]["model_name"].as_str().map(|m| clean_text(m, 100));
    (!name.is_empty()).then_some((name, model))
}

/// Look at what's at a description address.
pub async fn identify(location: &str) -> DriverResult<Found> {
    let url = Url::parse(location).map_err(|_| DriverError::Refused("not an address".into()))?;
    let d = describe(&url, &get(&url).await?).map_err(DriverError::Refused)?;
    // gmediarender claims video, but mostly sits behind plain speakers.
    let audio_only = d.model.eq_ignore_ascii_case("gmediarender");
    let mut video = false;
    if let Some(cm) = d.connection_manager.as_ref().filter(|_| !audio_only) {
        if let Ok(reply) = soap(cm, "GetProtocolInfo", &[]).await {
            video = reply.text_of("Sink").contains(":video/");
        }
    }
    Ok(Found {
        kind: Kind::Upnp,
        key: format!("upnp:{}", d.udn).chars().take(191).collect(),
        name: if d.name.is_empty() { d.model.clone() } else { d.name },
        model: (!d.model.is_empty()).then_some(d.model),
        address: location.to_string(),
        video,
    })
}

/// Whether an advertised description address is on the device that advertised it.
pub fn advertised_by(location: &str, sender: IpAddr) -> bool {
    let Ok(url) = Url::parse(location) else { return false };
    let host = match url.host() {
        Some(url::Host::Ipv4(ip)) => IpAddr::V4(ip),
        Some(url::Host::Ipv6(ip)) => IpAddr::V6(ip),
        _ => return false,
    };
    url.scheme() == "http" && url_guard::effective_ip(host) == url_guard::effective_ip(sender)
}

// ---------------------------------------------------------------------------------------------
// SOAP
// ---------------------------------------------------------------------------------------------

/// Call an action; returns the response element, whose children are its values.
async fn soap(service: &Service, action: &str, args: &[(&str, String)]) -> DriverResult<Node> {
    use quick_xml::escape::escape;
    url_guard::ensure_safe_public_url_async(service.control.as_str()).await.map_err(DriverError::Refused)?;
    let kind = escape(service.kind.as_str());
    let args: String = args.iter().map(|(name, value)| format!("<{name}>{}</{name}>", escape(value.as_str()))).collect();
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:{action} xmlns:u=\"{kind}\">{args}</u:{action}></s:Body></s:Envelope>"
    );
    let request = HTTP
        .post(service.control.clone())
        .header("Content-Type", "text/xml; charset=\"utf-8\"")
        .header("SOAPAction", format!("\"{}#{action}\"", clean_text(&service.kind, 120)))
        .body(body);
    let (status, reply) = send(request).await?;
    let xml = Node::parse(&reply).map_err(DriverError::Refused)?;
    let body = xml.find("Body");
    if let Some(fault) = body.and_then(|b| b.child("Fault")) {
        let error = fault.find("UPnPError");
        let text = |n: &str| clean_text(error.map_or("", |e| e.text_of(n)), 80);
        return Err(DriverError::Refused(format!("{action}: {} {}", text("errorCode"), text("errorDescription"))));
    }
    let wanted = format!("{action}Response");
    match xml.children.into_iter().find(|n| n.name == "Envelope").and_then(|e| e.children.into_iter().find(|n| n.name == "Body")) {
        Some(body) if status == 200 => body.children.into_iter().find(|n| n.name == wanted).ok_or_else(|| DriverError::Refused(format!("{action}: unexpected reply"))),
        _ => Err(DriverError::Refused(format!("{action}: HTTP {status}"))),
    }
}

/// `H:MM:SS`.
pub fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    format!("{}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60)
}

/// `H:MM:SS[.fraction]` → seconds; `None` for `NOT_IMPLEMENTED` and other non-times.
pub fn parse_clock(text: &str) -> Option<f64> {
    let mut parts = text.trim().split(':');
    let (h, m, s) = (parts.next()?, parts.next()?, parts.next()?);
    let s = s.split_once('.').map_or(s, |(s, _)| s);
    let n = |v: &str| v.parse::<u32>().ok().map(f64::from);
    (parts.next().is_none()).then_some(())?;
    Some(n(h)? * 3600.0 + n(m)? * 60.0 + n(s)?)
}

fn didl(media: &Media) -> String {
    use quick_xml::escape::escape;
    let art = media.artwork.as_deref().map(|a| format!("<upnp:albumArtURI>{}</upnp:albumArtURI>", escape(a))).unwrap_or_default();
    let class = if media.video { "object.item.videoItem" } else { "object.item.audioItem.musicTrack" };
    let duration = if media.duration > 0.0 { format!(" duration=\"{}.000\"", clock(media.duration)) } else { String::new() };
    format!(
        "<DIDL-Lite xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:upnp=\"urn:schemas-upnp-org:metadata-1-0/upnp/\"><item id=\"1\" parentID=\"0\" restricted=\"1\"><dc:title>{}</dc:title><dc:creator>{}</dc:creator><upnp:artist>{}</upnp:artist>{art}<upnp:class>{class}</upnp:class><res protocolInfo=\"http-get:*:{}:{DLNA}\"{duration}>{}</res></item></DIDL-Lite>",
        escape(media.title.as_str()),
        escape(media.subtitle.as_str()),
        escape(media.subtitle.as_str()),
        media.content_type,
        escape(media.content.url.as_str())
    )
}

// ---------------------------------------------------------------------------------------------
// Driver
// ---------------------------------------------------------------------------------------------

struct Loaded {
    content: Content,
    at: Instant,
    started: bool,
    position: f64,
    seen: Instant,
    duration: f64,
}

pub struct Renderer {
    device: Description,
    max_volume: f64,
    volume: Option<f64>,
    muted: Option<bool>,
    volume_at: Option<Instant>,
    loaded: Option<Loaded>,
}

impl Renderer {
    pub async fn connect(location: &str) -> DriverResult<Self> {
        let url = Url::parse(location).map_err(|_| DriverError::Refused("not an address".into()))?;
        let device = describe(&url, &get(&url).await?).map_err(DriverError::Refused)?;
        let mut max_volume = 100.0;
        if let Some(scpd) = device.rendering.as_ref().and_then(|r| r.scpd.as_ref()) {
            if let Ok(xml) = get(scpd).await {
                max_volume = volume_maximum(&xml).unwrap_or(max_volume);
            }
        }
        Ok(Self { device, max_volume, volume: None, muted: None, volume_at: None, loaded: None })
    }

    async fn transport(&self, action: &str, args: &[(&str, String)]) -> DriverResult<Node> {
        let mut all = vec![("InstanceID", "0".to_string())];
        all.extend(args.iter().cloned());
        soap(&self.device.transport, action, &all).await
    }

    async fn rendering(&self, action: &str, args: &[(&str, String)]) -> DriverResult<Node> {
        let service = self.device.rendering.as_ref().ok_or_else(|| DriverError::Refused("no volume control".into()))?;
        let mut all = vec![("InstanceID", "0".to_string()), ("Channel", "Master".to_string())];
        all.extend(args.iter().cloned());
        soap(service, action, &all).await
    }

    async fn read_volume(&mut self) {
        if self.device.rendering.is_none() || self.volume_at.is_some_and(|at| at.elapsed() < VOLUME_EVERY) {
            return;
        }
        self.volume_at = Some(Instant::now());
        if let Ok(v) = self.rendering("GetVolume", &[]).await {
            self.volume = v.text_of("CurrentVolume").parse::<f64>().ok().map(|v| (v / self.max_volume * 100.0).clamp(0.0, 100.0));
        }
        if let Ok(v) = self.rendering("GetMute", &[]).await {
            self.muted = Some(matches!(v.text_of("CurrentMute"), "1" | "true" | "True"));
        }
    }

    async fn state(&self) -> DriverResult<(String, bool)> {
        let info = self.transport("GetTransportInfo", &[]).await?;
        Ok((info.text_of("CurrentTransportState").to_string(), info.text_of("CurrentTransportStatus") == "ERROR_OCCURRED"))
    }
}

fn volume_maximum(scpd: &Node) -> Option<f64> {
    let mut variables = Vec::new();
    scpd.all("stateVariable", &mut variables);
    let volume = variables.into_iter().find(|v| v.text_of("name") == "Volume")?;
    volume.child("allowedValueRange")?.text_of("maximum").parse::<f64>().ok().filter(|m| (1.0..=65_535.0).contains(m))
}

#[async_trait::async_trait]
impl Driver for Renderer {
    async fn status(&mut self) -> DriverResult<Status> {
        let (mut state, mut failed) = self.state().await?;
        self.read_volume().await;
        let (volume, muted) = (self.volume, self.muted);
        let status = |doing, position, duration| Ok(Status { doing, position, duration, volume, muted });
        let busy = matches!(state.as_str(), "PLAYING" | "TRANSITIONING" | "PAUSED_PLAYBACK");
        if self.loaded.is_none() {
            return status(if state == "PLAYING" { Doing::Other } else { Doing::Nothing }, None, None);
        }
        let info = self.transport("GetPositionInfo", &[]).await?;
        let content = self.loaded.as_ref().unwrap().content.clone();
        let foreign = |uri: &str| !uri.is_empty() && uri != "NOT_IMPLEMENTED" && !content.matches(uri);
        if foreign(info.text_of("TrackURI")) {
            // Some report the address they were redirected to here; the other one is what was set.
            let set = self.transport("GetMediaInfo", &[]).await?;
            if foreign(set.text_of("CurrentURI")) || set.text_of("CurrentURI").is_empty() {
                return status(if busy { Doing::Other } else { Doing::Ours(Play::Stopped) }, None, None);
            }
        }
        // Back at 0: it may have stopped since it was asked for its state.
        let at_start = parse_clock(info.text_of("RelTime")).is_some_and(|p| p < 1.0);
        if at_start && state == "PLAYING" && self.loaded.as_ref().is_some_and(|l| l.position > SEEK_SLACK) {
            (state, failed) = self.state().await?;
        }
        let loaded = self.loaded.as_mut().unwrap();
        if let Some(d) = parse_clock(info.text_of("TrackDuration")).filter(|d| *d > 0.0) {
            loaded.duration = d;
        }
        let duration = (loaded.duration > 0.0).then_some(loaded.duration);
        let play = match state.as_str() {
            _ if failed => Play::Failed,
            "PLAYING" => Play::Playing,
            "PAUSED_PLAYBACK" => Play::Paused,
            "TRANSITIONING" => Play::Buffering,
            // Stopped: a renderer doesn't say why.
            _ if !loaded.started => {
                if loaded.at.elapsed() < START_TIMEOUT { Play::Buffering } else { Play::Failed }
            }
            _ => {
                let reached = loaded.position + loaded.seen.elapsed().as_secs_f64().min(10.0);
                if loaded.duration > 0.0 && reached + END_SLACK >= loaded.duration { Play::Finished } else { Play::Stopped }
            }
        };
        // Not every renderer says where it is.
        let told = parse_clock(info.text_of("RelTime"));
        if matches!(play, Play::Playing | Play::Paused) {
            loaded.started = true;
            if let Some(p) = told {
                loaded.position = p;
                loaded.seen = Instant::now();
            }
        }
        let position = told.filter(|_| matches!(play, Play::Playing | Play::Paused));
        status(Doing::Ours(play), position, duration)
    }

    async fn load(&mut self, media: &Media) -> DriverResult<()> {
        // Several renderers refuse a new address while they play.
        if self.state().await?.0 != "STOPPED" {
            let _ = self.transport("Stop", &[]).await;
        }
        self.transport("SetAVTransportURI", &[("CurrentURI", media.content.url.clone()), ("CurrentURIMetaData", didl(media))]).await?;
        let now = Instant::now();
        self.loaded = Some(Loaded { content: media.content.clone(), at: now, started: false, position: media.position, seen: now, duration: media.duration });
        self.play().await?;
        if media.position < 1.0 {
            return Ok(());
        }
        // Seeking only works once it plays, and some take a seek before that and forget it.
        // Playing on from 0 would lose the listener's place, so look where it is.
        let mut deadline = Instant::now() + START_TIMEOUT;
        let mut playing = false;
        let mut asked: Option<Instant> = None;
        // Seeks after which it still said 0. Some say that wherever they are.
        let mut zeros = 0;
        loop {
            let (state, failed) = self.state().await?;
            if failed || Instant::now() > deadline {
                let _ = self.transport("Stop", &[]).await;
                return Err(DriverError::Refused("it didn't start where it should".into()));
            }
            if state == "PLAYING" {
                if !std::mem::replace(&mut playing, true) {
                    deadline = Instant::now() + START_TIMEOUT;
                }
                if let Some(asked) = asked {
                    match parse_clock(self.transport("GetPositionInfo", &[]).await?.text_of("RelTime")) {
                        Some(at) if at + SEEK_SLACK < media.position => {
                            // 0 can be a device that's still getting there.
                            if asked.elapsed() < if at > 0.0 { Duration::from_secs(1) } else { Duration::from_secs(3) } {
                                tokio::time::sleep(Duration::from_millis(300)).await;
                                continue;
                            }
                            zeros = if at > 0.0 { 0 } else { zeros + 1 };
                            if zeros == 3 {
                                return Ok(());
                            }
                        }
                        _ => return Ok(()),
                    }
                }
                if self.seek(media.position).await.is_ok() {
                    asked = Some(Instant::now());
                }
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }

    async fn play(&mut self) -> DriverResult<()> {
        self.transport("Play", &[("Speed", "1".into())]).await.map(drop)
    }

    async fn pause(&mut self) -> DriverResult<()> {
        self.transport("Pause", &[]).await.map(drop)
    }

    async fn stop(&mut self) -> DriverResult<()> {
        if self.loaded.take().is_none() {
            return Ok(());
        }
        self.transport("Stop", &[]).await.map(drop)
    }

    async fn seek(&mut self, position: f64) -> DriverResult<()> {
        self.transport("Seek", &[("Unit", "REL_TIME".into()), ("Target", clock(position))]).await?;
        if let Some(l) = self.loaded.as_mut() {
            l.position = position;
            l.seen = Instant::now();
        }
        Ok(())
    }

    async fn set_volume(&mut self, percent: f64) -> DriverResult<()> {
        let level = (percent.clamp(0.0, 100.0) / 100.0 * self.max_volume).round() as u32;
        self.rendering("SetVolume", &[("DesiredVolume", level.to_string())]).await?;
        self.volume = Some(percent);
        Ok(())
    }

    async fn set_muted(&mut self, muted: bool) -> DriverResult<()> {
        self.rendering("SetMute", &[("DesiredMute", if muted { "1" } else { "0" }.into())]).await?;
        self.muted = Some(muted);
        Ok(())
    }

    async fn set_speed(&mut self, _: f64) -> DriverResult<()> {
        Err(DriverError::Refused("it only plays at normal speed".into()))
    }

    fn adopt(&mut self, content: Content, _: Option<String>) {
        let now = Instant::now();
        self.loaded = Some(Loaded { content, at: now, started: true, position: 0.0, seen: now, duration: 0.0 });
    }

    fn app_session(&self) -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICE: &str = r#"<?xml version="1.0"?><root xmlns="urn:schemas-upnp-org:device-1-0"><device><deviceType>urn:schemas-upnp-org:device:MediaRenderer:1</deviceType>
        <friendlyName>Kitchen &amp; hall</friendlyName><modelName>M1</modelName><UDN>uuid:1</UDN><serviceList>
        <service><serviceType>urn:schemas-upnp-org:service:AVTransport:1</serviceType><controlURL>CONTROL</controlURL><SCPDURL>/av.xml</SCPDURL></service>
        </serviceList></device></root>"#;

    fn description(control: &str) -> Result<Description, String> {
        describe(&Url::parse("http://192.168.1.9:49152/desc.xml").unwrap(), &Node::parse(&DEVICE.replace("CONTROL", control)).unwrap())
    }

    #[test]
    fn a_description_names_the_device_and_its_controls() {
        let d = description("ctl/av").unwrap();
        assert_eq!((d.name.as_str(), d.udn.as_str()), ("Kitchen & hall", "uuid:1"));
        assert_eq!(d.transport.control.as_str(), "http://192.168.1.9:49152/ctl/av");
    }

    #[test]
    fn controls_on_another_host_are_refused() {
        for control in ["http://192.168.1.1/admin", "http://169.254.169.254/latest", "//evil.example/x", "file:///etc/passwd", "http://user@192.168.1.9/x"] {
            assert!(description(control).is_err(), "{control}");
        }
    }

    #[test]
    fn hostile_xml_is_refused() {
        let bomb = r#"<!DOCTYPE lolz [<!ENTITY a "aaaa"><!ENTITY b "&a;&a;&a;">]><root>&b;</root>"#;
        assert!(Node::parse(bomb).unwrap_err().contains("DOCTYPE"));
        assert!(Node::parse("<root>&unknown;</root>").is_err());
        assert!(Node::parse(&"<a>".repeat(100)).is_err());
        assert!(Node::parse(&format!("<r>{}</r>", "<a/>".repeat(MAX_NODES + 1))).is_err());
        assert!(Node::parse("<a><b></a>").is_err());
    }

    #[test]
    fn only_the_advertiser_can_be_advertised() {
        let ip: IpAddr = "192.168.1.9".parse().unwrap();
        assert!(advertised_by("http://192.168.1.9:80/d.xml", ip));
        for bad in ["http://192.168.1.1/d.xml", "http://nas.lan/d.xml", "https://192.168.1.9/", "gopher://192.168.1.9/", "nonsense"] {
            assert!(!advertised_by(bad, ip), "{bad}");
        }
    }

    #[test]
    fn times() {
        assert_eq!(clock(3725.9), "1:02:05");
        assert_eq!(parse_clock("1:02:05"), Some(3725.0));
        assert_eq!(parse_clock("00:00:05.250"), Some(5.0));
        for bad in ["NOT_IMPLEMENTED", "", "1:2", "1:2:3:4", "-1:00:00"] {
            assert_eq!(parse_clock(bad), None, "{bad}");
        }
    }
}
