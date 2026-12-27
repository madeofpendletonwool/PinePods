//! A Chromecast and a UPnP renderer on loopback that speak the real protocols: mDNS, TLS and
//! Cast v2 frames, or SSDP, HTTP and SOAP. They fetch what they're told to play like a real
//! device would, and play it on a clock tests can move.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::extract::State as AxumState;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use pinepods_api::services::cast::chromecast::Frame;
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, UdpSocket};
use tokio::task::JoinHandle;

#[derive(Debug, Clone, Default)]
pub struct Fetched {
    pub status: u16,
    pub content_type: String,
    pub bytes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum State {
    #[default]
    Idle,
    Playing,
    Paused,
}

/// What both devices have in common.
#[derive(Debug, Default)]
pub struct Player {
    pub url: String,
    /// What it was told about the media.
    pub info: String,
    pub state: State,
    pub duration: f64,
    pub speed: f64,
    pub volume: f64,
    pub muted: bool,
    /// How it became idle.
    pub ended: &'static str,
    pub session: i64,
    /// Another app has the device.
    pub other_app: bool,
    pub commands: Vec<String>,
    pub fetched: Vec<Fetched>,
    /// Neither answers nor listens.
    pub offline: bool,
    /// Seeks it says yes to and forgets, as renderers do that aren't ready yet.
    pub forgets_seeks: u32,
    /// Looks at it after a load that still find it loading.
    pub slow_loads: u32,
    /// Looks at it after a load that it answers with an error.
    pub busy_loads: u32,
    /// Reaches the end between being asked for its state and for its position.
    pub ends_mid_look: bool,
    /// Says it plays before it has fetched anything, and goes on saying so.
    pub claims_to_play: bool,
    /// Gets no more data, but goes on saying it plays.
    pub stuck: bool,
    /// Always says it's at 0:00:00.
    pub no_clock: bool,
    /// Takes this long to answer `Play`.
    pub dawdles: std::time::Duration,
    busy: u32,
    base: f64,
    since: Option<Instant>,
}

impl Player {
    pub fn position(&self) -> f64 {
        let moved = if self.state == State::Playing && !self.stuck { self.since.map_or(0.0, |s| s.elapsed().as_secs_f64() * self.speed) } else { 0.0 };
        self.base + moved
    }

    fn set(&mut self, position: f64, state: State) {
        (self.base, self.state, self.since) = (position, state, Some(Instant::now()));
    }

    fn load(&mut self, url: &str, info: &str, duration: f64, position: f64, speed: f64) {
        self.url = url.into();
        self.info = info.into();
        self.duration = duration;
        self.speed = speed;
        self.session += 1;
        self.ended = "";
        self.other_app = false;
        self.busy = self.busy_loads;
        self.set(position, State::Playing);
    }

    /// Reach the end when the clock does.
    fn settle(&mut self) {
        if self.state == State::Playing && self.duration > 0.0 && self.position() >= self.duration {
            self.ended = "FINISHED";
            self.set(self.duration, State::Idle);
        }
    }

    /// Move the clock, as if time went by; not a command.
    pub fn jump(&mut self, position: f64) {
        self.set(position, self.state);
    }

    /// Someone else starts something on it.
    pub fn take_over(&mut self) {
        self.other_app = true;
        self.url = "https://music.example/song.mp3".into();
        self.set(0.0, State::Playing);
    }

    pub fn stop_by_hand(&mut self) {
        self.ended = "CANCELLED";
        self.set(0.0, State::Idle);
    }
}

pub type Shared = Arc<Mutex<Player>>;

fn player() -> Shared {
    Arc::new(Mutex::new(Player { volume: 40.0, speed: 1.0, ..Default::default() }))
}

/// Fetch the start of a link, as a device does before it plays. Only this machine's links are
/// fetched; anything else counts as playable.
async fn fetch(player: &Shared, url: &str) -> bool {
    if !url.starts_with("http://127.0.0.1:") {
        return true;
    }
    let Ok(r) = reqwest::Client::new().get(url).header("Range", "bytes=0-").send().await else { return false };
    let status = r.status().as_u16();
    let content_type = r.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
    let bytes = r.bytes().await.map_or(0, |b| b.len());
    player.lock().unwrap().fetched.push(Fetched { status, content_type, bytes });
    matches!(status, 200 | 206)
}

pub struct FakeDevice {
    pub player: Shared,
    /// Where it answers.
    pub address: String,
    /// Where it answers searches.
    pub search: SocketAddr,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for FakeDevice {
    fn drop(&mut self) {
        self.tasks.iter().for_each(|t| t.abort());
    }
}

impl FakeDevice {
    pub fn with<T>(&self, f: impl FnOnce(&mut Player) -> T) -> T {
        f(&mut self.player.lock().unwrap())
    }

    pub fn commands(&self) -> Vec<String> {
        self.with(|p| p.commands.clone())
    }
}

// ---------------------------------------------------------------------------------------------
// Chromecast
// ---------------------------------------------------------------------------------------------

/// A record: name, type, data.
fn record(out: &mut Vec<u8>, name: &str, kind: u16, data: &[u8]) {
    write_name(out, name);
    out.extend_from_slice(&kind.to_be_bytes());
    out.extend_from_slice(&0x8001u16.to_be_bytes());
    out.extend_from_slice(&120u32.to_be_bytes());
    out.extend_from_slice(&(data.len() as u16).to_be_bytes());
    out.extend_from_slice(data);
}

fn write_name(out: &mut Vec<u8>, name: &str) {
    for label in name.split('.') {
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
}

/// What a Chromecast answers to a search for `_googlecast._tcp.local`.
fn mdns_answer(id: &str, name: &str, port: u16) -> Vec<u8> {
    let service = "_googlecast._tcp.local";
    let instance = format!("Chromecast-{id}.{service}");
    let mut out = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 3];
    let mut data = Vec::new();
    write_name(&mut data, &instance);
    record(&mut out, service, 12, &data);
    let mut data = Vec::new();
    for text in [format!("id={id}"), format!("fn={name}"), "md=Chromecast Ultra".into(), "ca=4101".into()] {
        data.push(text.len() as u8);
        data.extend_from_slice(text.as_bytes());
    }
    record(&mut out, &instance, 16, &data);
    let mut data = vec![0, 0, 0, 0];
    data.extend_from_slice(&port.to_be_bytes());
    write_name(&mut data, &format!("{id}.local"));
    record(&mut out, &instance, 33, &data);
    record(&mut out, &format!("{id}.local"), 1, &[127, 0, 0, 1]);
    out
}

fn tls() -> tokio_rustls::TlsAcceptor {
    let cert = rcgen::generate_simple_self_signed(vec!["chromecast".to_string()]).expect("certificate");
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.cert.der().clone()], rustls::pki_types::PrivateKeyDer::Pkcs8(cert.signing_key.serialize_der().into()))
        .expect("server config");
    tokio_rustls::TlsAcceptor::from(Arc::new(config))
}

pub async fn chromecast(name: &str) -> FakeDevice {
    let player = player();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let udp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let search = udp.local_addr().unwrap();
    let answer = mdns_answer(&format!("id{port}"), name, port);
    let searched = player.clone();
    let answering = tokio::spawn(async move {
        let mut buf = [0u8; 1500];
        while let Ok((_, from)) = udp.recv_from(&mut buf).await {
            if !searched.lock().unwrap().offline {
                // Someone else's nonsense on the same group must not matter.
                let _ = udp.send_to(&[0xff; 60], from).await;
                let _ = udp.send_to(&answer, from).await;
            }
        }
    });
    let shared = player.clone();
    let serving = tokio::spawn(async move {
        let acceptor = tls();
        let mut connections = tokio::task::JoinSet::new();
        while let Ok((tcp, _)) = listener.accept().await {
            if shared.lock().unwrap().offline {
                continue;
            }
            let (acceptor, player) = (acceptor.clone(), shared.clone());
            connections.spawn(async move {
                if let Ok(stream) = acceptor.accept(tcp).await {
                    let _ = cast_session(stream, player).await;
                }
            });
        }
    });
    FakeDevice { player, address: format!("127.0.0.1:{port}"), search, tasks: vec![answering, serving] }
}

fn receiver_status(p: &Player) -> Value {
    let app = |id: &str, name: &str| json!([{ "appId": id, "displayName": name, "sessionId": format!("s-{id}"), "transportId": format!("t-{id}"), "isIdleScreen": id == "E8C28D3C" }]);
    let applications = if p.other_app {
        app("SPOTIFY", "Music")
    } else if p.url.is_empty() {
        app("E8C28D3C", "Backdrop")
    } else {
        app("CC1AD845", "Default Media Receiver")
    };
    json!({ "type": "RECEIVER_STATUS", "status": { "applications": applications, "volume": { "level": p.volume / 100.0, "muted": p.muted } } })
}

fn media_status(p: &mut Player) -> Value {
    p.settle();
    let state = match p.state {
        State::Idle => "IDLE",
        State::Playing => "PLAYING",
        State::Paused => "PAUSED",
    };
    if p.session == 0 {
        return json!({ "type": "MEDIA_STATUS", "status": [] });
    }
    if p.slow_loads > 0 {
        p.slow_loads -= 1;
        let loading = json!({ "playerState": "LOADING", "mediaSessionId": p.session, "media": { "contentId": p.url } });
        return json!({ "type": "MEDIA_STATUS", "status": [{ "mediaSessionId": p.session, "playerState": "IDLE", "currentTime": 0, "media": { "contentId": p.url }, "extendedStatus": loading }] });
    }
    let mut status = json!({ "mediaSessionId": p.session, "playerState": state, "currentTime": p.position(), "playbackRate": p.speed });
    if p.state == State::Idle {
        status["idleReason"] = json!(p.ended);
    } else {
        status["media"] = json!({ "contentId": p.url, "duration": p.duration });
    }
    json!({ "type": "MEDIA_STATUS", "status": [status] })
}

async fn cast_session(stream: tokio_rustls::server::TlsStream<tokio::net::TcpStream>, player: Shared) -> std::io::Result<()> {
    let (mut read, mut write) = tokio::io::split(stream);
    loop {
        let frame = tokio::select! {
            f = Frame::read(&mut read) => f?,
            _ = async { while !player.lock().unwrap().offline { tokio::time::sleep(std::time::Duration::from_millis(20)).await } } => return Ok(()),
        };
        let v: Value = serde_json::from_str(&frame.payload).expect("the server sends JSON");
        let kind = v["type"].as_str().unwrap_or_default().to_string();
        let reply = match kind.as_str() {
            "PING" => Some(json!({ "type": "PONG" })),
            "CONNECT" | "PONG" | "CLOSE" => None,
            "LAUNCH" => {
                let mut p = player.lock().unwrap();
                p.commands.push(kind.clone());
                p.other_app = false;
                p.url = "launched".into();
                Some(receiver_status(&p))
            }
            "STOP" if frame.destination == "receiver-0" => {
                let mut p = player.lock().unwrap();
                p.commands.push(kind.clone());
                p.url.clear();
                p.session = 0;
                p.set(0.0, State::Idle);
                Some(receiver_status(&p))
            }
            "SET_VOLUME" => {
                let mut p = player.lock().unwrap();
                p.commands.push(kind.clone());
                if let Some(level) = v["volume"]["level"].as_f64() {
                    p.volume = level * 100.0;
                }
                if let Some(muted) = v["volume"]["muted"].as_bool() {
                    p.muted = muted;
                }
                Some(receiver_status(&p))
            }
            "GET_STATUS" if frame.destination == "receiver-0" => Some(receiver_status(&player.lock().unwrap())),
            "GET_STATUS" => Some(media_status(&mut player.lock().unwrap())),
            "LOAD" => {
                let url = v["media"]["contentId"].as_str().unwrap().to_string();
                player.lock().unwrap().commands.push(kind.clone());
                if fetch(&player, &url).await {
                    let mut p = player.lock().unwrap();
                    let number = |v: &Value, d: f64| v.as_f64().unwrap_or(d);
                    p.load(&url, &v["media"].to_string(), number(&v["media"]["duration"], 0.0), number(&v["currentTime"], 0.0), number(&v["playbackRate"], 1.0));
                    Some(media_status(&mut p))
                } else {
                    Some(json!({ "type": "LOAD_FAILED" }))
                }
            }
            _ => {
                let mut p = player.lock().unwrap();
                if v["mediaSessionId"].as_i64() != Some(p.session) {
                    Some(json!({ "type": "INVALID_REQUEST", "reason": "INVALID_MEDIA_SESSION_ID" }))
                } else {
                    p.commands.push(kind.clone());
                    let at = p.position();
                    match kind.as_str() {
                        "PLAY" => p.set(at, State::Playing),
                        "PAUSE" => p.set(at, State::Paused),
                        "SEEK" => {
                            let state = p.state;
                            p.set(v["currentTime"].as_f64().unwrap(), state)
                        }
                        "SET_PLAYBACK_RATE" => {
                            let state = p.state;
                            p.set(at, state);
                            p.speed = v["playbackRate"].as_f64().unwrap();
                        }
                        other => panic!("unexpected Cast message {other}"),
                    }
                    Some(media_status(&mut p))
                }
            }
        };
        if let Some(mut reply) = reply {
            reply["requestId"] = v["requestId"].clone();
            let frame = Frame { source: frame.destination, destination: frame.source, namespace: frame.namespace, payload: reply.to_string() };
            write.write_all(&frame.encode()).await?;
            write.flush().await?;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// UPnP
// ---------------------------------------------------------------------------------------------

pub fn renderer_description(name: &str, udn: &str) -> String {
    let service = |s: &str| format!("<service><serviceType>urn:schemas-upnp-org:service:{s}:1</serviceType><serviceId>urn:upnp-org:serviceId:{s}</serviceId><controlURL>/ctl/{s}</controlURL><SCPDURL>/{s}.xml</SCPDURL><eventSubURL>/evt/{s}</eventSubURL></service>");
    // Nested, as speakers with several roles do it.
    format!(
        r#"<?xml version="1.0"?><root xmlns="urn:schemas-upnp-org:device-1-0"><device><deviceType>urn:schemas-upnp-org:device:ZonePlayer:1</deviceType><friendlyName>Outer</friendlyName><deviceList>
        <device><deviceType>urn:schemas-upnp-org:device:MediaRenderer:1</deviceType><friendlyName>{name}</friendlyName><modelName>Model &amp; 1</modelName><UDN>uuid:{udn}</UDN>
        <serviceList>{}{}{}</serviceList></device></deviceList></device></root>"#,
        service("AVTransport"),
        service("RenderingControl"),
        service("ConnectionManager"),
    )
}

#[derive(Clone)]
struct Renderer {
    player: Shared,
    /// What it answers for its description.
    description: Arc<Mutex<Response2>>,
}

/// Status, extra header, body.
type Response2 = (u16, Option<(String, String)>, String);

pub struct FakeRenderer {
    pub device: FakeDevice,
    description: Arc<Mutex<Response2>>,
    location: Arc<Mutex<String>>,
}

impl std::ops::Deref for FakeRenderer {
    type Target = FakeDevice;
    fn deref(&self) -> &FakeDevice {
        &self.device
    }
}

impl FakeRenderer {
    /// Answer this instead of an honest description.
    pub fn describe(&self, status: u16, header: Option<(&str, &str)>, body: &str) {
        *self.description.lock().unwrap() = (status, header.map(|(a, b)| (a.into(), b.into())), body.into());
    }

    /// Answer searches with another address.
    pub fn advertise(&self, location: &str) {
        *self.location.lock().unwrap() = location.into();
    }
}

pub async fn renderer(name: &str) -> FakeRenderer {
    let player = player();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let description = Arc::new(Mutex::new((200, None, renderer_description(name, &format!("fake-{port}")))));
    let state = Renderer { player: player.clone(), description: description.clone() };
    let app = axum::Router::new().fallback(upnp_request).with_state(state);
    let serving = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let udp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let search = udp.local_addr().unwrap();
    let address = format!("http://127.0.0.1:{port}/description.xml");
    let location = Arc::new(Mutex::new(address.clone()));
    let (searched, at) = (player.clone(), location.clone());
    let answering = tokio::spawn(async move {
        let mut buf = [0u8; 1500];
        while let Ok((n, from)) = udp.recv_from(&mut buf).await {
            let asked = String::from_utf8_lossy(&buf[..n]).to_string();
            assert!(asked.starts_with("M-SEARCH * HTTP/1.1\r\n") && asked.contains("MAN: \"ssdp:discover\""), "{asked}");
            let answer = format!("HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age=1800\r\nLOCATION: {}\r\nST: urn:schemas-upnp-org:device:MediaRenderer:1\r\n\r\n", at.lock().unwrap());
            if !searched.lock().unwrap().offline {
                let _ = udp.send_to(answer.as_bytes(), from).await;
            }
        }
    });
    FakeRenderer { device: FakeDevice { player, address, search, tasks: vec![serving, answering] }, description, location }
}

fn clock(t: f64) -> String {
    let t = t as u64;
    format!("{}:{:02}:{:02}", t / 3600, t % 3600 / 60, t % 60)
}

/// The text of a flat element, with entities resolved.
fn element(xml: &str, name: &str) -> String {
    let Some((_, rest)) = xml.split_once(&format!("<{name}>")) else { return String::new() };
    let text = rest.split_once(&format!("</{name}>")).map_or("", |(t, _)| t);
    text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

async fn upnp_request(AxumState(s): AxumState<Renderer>, uri: axum::http::Uri, headers: HeaderMap, body: String) -> Response {
    let xml = |body: String| ([(header::CONTENT_TYPE, "text/xml")], body).into_response();
    if s.player.lock().unwrap().offline {
        // Long enough for the caller to give up.
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    }
    let path = uri.path();
    if path == "/description.xml" {
        let (status, extra, body) = s.description.lock().unwrap().clone();
        let mut r = (StatusCode::from_u16(status).unwrap(), body).into_response();
        if let Some((k, v)) = extra {
            r.headers_mut().insert(header::HeaderName::from_bytes(k.as_bytes()).unwrap(), v.parse().unwrap());
        }
        return r;
    }
    if path == "/RenderingControl.xml" {
        // Its volume goes to 50.
        return xml("<scpd><serviceStateTable><stateVariable><name>Volume</name><allowedValueRange><minimum>0</minimum><maximum>50</maximum></allowedValueRange></stateVariable></serviceStateTable></scpd>".into());
    }
    let Some(service) = path.strip_prefix("/ctl/") else { return StatusCode::NOT_FOUND.into_response() };
    let action = headers.get("soapaction").and_then(|v| v.to_str().ok()).unwrap_or_default().trim_matches('"').to_string();
    let (kind, action) = action.split_once('#').expect("a SOAPAction header");
    assert_eq!(kind, format!("urn:schemas-upnp-org:service:{service}:1"));
    let arg = |name: &str| element(&body, name);
    let fault = |code: u32, text: &str| {
        let body = format!("<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\"><s:Body><s:Fault><faultcode>s:Client</faultcode><faultstring>UPnPError</faultstring><detail><UPnPError><errorCode>{code}</errorCode><errorDescription>{text}</errorDescription></UPnPError></detail></s:Fault></s:Body></s:Envelope>");
        (StatusCode::INTERNAL_SERVER_ERROR, body).into_response()
    };
    if action == "Play" {
        let url = {
            let mut p = s.player.lock().unwrap();
            p.commands.push(action.to_string());
            if p.state == State::Paused {
                let at = p.position();
                p.set(at, State::Playing);
                None
            } else {
                Some(p.url.clone())
            }
        };
        if let Some(url) = url {
            if !fetch(&s.player, &url).await && !s.player.lock().unwrap().claims_to_play {
                return fault(716, "Resource not found");
            }
            let mut p = s.player.lock().unwrap();
            let (info, duration) = (p.info.clone(), p.duration);
            p.load(&url, &info, duration, 0.0, 1.0);
        }
    }
    let dawdles = s.player.lock().unwrap().dawdles;
    if action == "Play" {
        tokio::time::sleep(dawdles).await;
    }
    let mut p = s.player.lock().unwrap();
    p.settle();
    if !action.starts_with("Get") && action != "Play" {
        p.commands.push(action.to_string());
    }
    let at = p.position();
    let values = match action {
        "Play" => vec![],
        "SetAVTransportURI" => {
            p.url = arg("CurrentURI");
            p.info = arg("CurrentURIMetaData");
            let length = p.info.split_once("duration=\"").and_then(|(_, r)| r.split_once('.')).map(|(t, _)| t.to_string());
            p.duration = length.map_or(0.0, |t| t.split(':').fold(0.0, |s, part| s * 60.0 + part.parse::<f64>().unwrap()));
            p.set(0.0, State::Idle);
            vec![]
        }
        "Pause" => {
            p.set(at, State::Paused);
            vec![]
        }
        "Stop" => {
            p.set(0.0, State::Idle);
            vec![]
        }
        "Seek" => {
            if p.state == State::Idle {
                return fault(701, "Transition not available");
            }
            assert_eq!(arg("Unit"), "REL_TIME");
            let to = arg("Target").split(':').fold(0.0, |s, part| s * 60.0 + part.parse::<f64>().unwrap());
            if p.forgets_seeks > 0 {
                p.forgets_seeks -= 1;
            } else {
                let state = p.state;
                p.set(to, state);
            }
            vec![]
        }
        "GetTransportInfo" if p.busy > 0 => {
            p.busy -= 1;
            return fault(501, "Action Failed");
        }
        "GetTransportInfo" => {
            let state = match p.state {
                State::Idle => "STOPPED",
                State::Playing => "PLAYING",
                State::Paused => "PAUSED_PLAYBACK",
            };
            vec![("CurrentTransportState", state.into()), ("CurrentTransportStatus", "OK".into()), ("CurrentSpeed", "1".into())]
        }
        "GetPositionInfo" if p.ends_mid_look && p.state == State::Playing => {
            p.set(0.0, State::Idle);
            vec![("Track", "1".into()), ("TrackDuration", clock(p.duration)), ("TrackURI", p.url.clone()), ("RelTime", clock(0.0)), ("AbsTime", "NOT_IMPLEMENTED".into())]
        }
        "GetPositionInfo" => vec![("Track", "1".into()), ("TrackDuration", clock(p.duration)), ("TrackURI", p.url.clone()), ("RelTime", clock(if p.no_clock { 0.0 } else { at })), ("AbsTime", "NOT_IMPLEMENTED".into())],
        "GetMediaInfo" => vec![("NrTracks", "1".into()), ("CurrentURI", p.url.clone())],
        "GetVolume" => vec![("CurrentVolume", ((p.volume / 2.0) as u32).to_string())],
        "SetVolume" => {
            p.volume = arg("DesiredVolume").parse::<f64>().unwrap() * 2.0;
            vec![]
        }
        "GetMute" => vec![("CurrentMute", (p.muted as u8).to_string())],
        "SetMute" => {
            p.muted = arg("DesiredMute") == "1";
            vec![]
        }
        "GetProtocolInfo" => vec![("Source", String::new()), ("Sink", "http-get:*:audio/mpeg:*".into())],
        other => panic!("unexpected action {other}"),
    };
    let values: String = values.iter().map(|(k, v)| format!("<{k}>{}</{k}>", super::rss::esc(v))).collect();
    xml(format!("<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\"><s:Body><u:{action}Response xmlns:u=\"{kind}\">{values}</u:{action}Response></s:Body></s:Envelope>"))
}
