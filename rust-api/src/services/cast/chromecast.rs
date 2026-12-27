//! Google Cast (v2): JSON messages in small protobuf frames over TLS, on port 8009.
//!
//! The server starts Google's Default Media Receiver on the device and hands it an address to
//! play. Nothing here needs Google's servers or scripts; the device itself loads the receiver.
//!
//! A device's certificate is self-signed, so the connection is private but the device isn't
//! authenticated: whoever answers at its address gets the link to one episode, never a login.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};

use super::driver::*;
use crate::services::url_guard;

const NS_CONNECTION: &str = "urn:x-cast:com.google.cast.tp.connection";
const NS_HEARTBEAT: &str = "urn:x-cast:com.google.cast.tp.heartbeat";
const NS_RECEIVER: &str = "urn:x-cast:com.google.cast.receiver";
const NS_MEDIA: &str = "urn:x-cast:com.google.cast.media";
const DEFAULT_MEDIA_RECEIVER: &str = "CC1AD845";
/// The device's ambient screen.
const BACKDROP: &str = "E8C28D3C";
const SENDER: &str = "sender-pinepods";
const PLATFORM: &str = "receiver-0";

/// Frames are at most 64 KB.
const MAX_FRAME: usize = 64 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);
/// A TV may have to wake up first.
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(20);
const LOAD_TIMEOUT: Duration = Duration::from_secs(20);
const PING_EVERY: Duration = Duration::from_secs(5);
const DEAD_AFTER: Duration = Duration::from_secs(15);

// ---------------------------------------------------------------------------------------------
// Frames
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Frame {
    pub source: String,
    pub destination: String,
    pub namespace: String,
    /// JSON text; empty for the binary messages nothing here uses.
    pub payload: String,
}

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn varint(buf: &mut &[u8]) -> Option<u64> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let (&b, rest) = buf.split_first()?;
        *buf = rest;
        v |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

impl Frame {
    /// With its length in front.
    pub fn encode(&self) -> Vec<u8> {
        let mut body = vec![0x08, 0x00]; // protocol_version = CASTV2_1_0
        for (tag, text) in [(0x12u8, &self.source), (0x1a, &self.destination), (0x22, &self.namespace)] {
            body.push(tag);
            put_varint(&mut body, text.len() as u64);
            body.extend_from_slice(text.as_bytes());
        }
        body.extend_from_slice(&[0x28, 0x00, 0x32]); // payload_type = STRING, payload_utf8
        put_varint(&mut body, self.payload.len() as u64);
        body.extend_from_slice(self.payload.as_bytes());
        let mut out = (body.len() as u32).to_be_bytes().to_vec();
        out.extend(body);
        out
    }

    pub fn decode(mut buf: &[u8]) -> Option<Frame> {
        let mut frame = Frame::default();
        while !buf.is_empty() {
            let key = varint(&mut buf)?;
            match key & 7 {
                0 => {
                    varint(&mut buf)?;
                }
                1 => buf = buf.get(8..)?,
                5 => buf = buf.get(4..)?,
                2 => {
                    let len = usize::try_from(varint(&mut buf)?).ok()?;
                    let (value, rest) = (buf.get(..len)?, buf.get(len..)?);
                    buf = rest;
                    let field = match key >> 3 {
                        2 => &mut frame.source,
                        3 => &mut frame.destination,
                        4 => &mut frame.namespace,
                        6 => &mut frame.payload,
                        _ => continue,
                    };
                    *field = String::from_utf8(value.to_vec()).ok()?;
                }
                _ => return None,
            }
        }
        Some(frame)
    }

    pub async fn read(from: &mut (impl AsyncRead + Unpin)) -> std::io::Result<Frame> {
        let bad = |what: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, what.to_string());
        let len = from.read_u32().await? as usize;
        if len > MAX_FRAME {
            return Err(bad("oversized frame"));
        }
        let mut buf = vec![0; len];
        from.read_exact(&mut buf).await?;
        Frame::decode(&buf).ok_or_else(|| bad("malformed frame"))
    }
}

// ---------------------------------------------------------------------------------------------
// Connection
// ---------------------------------------------------------------------------------------------

/// Cast devices make their own certificates; see the module's note.
#[derive(Debug)]
struct AnyCertificate(Arc<rustls::crypto::CryptoProvider>);

impl ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(&self, _: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &rustls::DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }
    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &rustls::DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

static TLS: LazyLock<Arc<rustls::ClientConfig>> = LazyLock::new(|| {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    Arc::new(
        rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .expect("TLS versions")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AnyCertificate(provider)))
            .with_no_client_auth(),
    )
});

#[derive(Debug, Clone, Default)]
struct App {
    id: String,
    session: String,
    transport: String,
    idle_screen: bool,
}

#[derive(Debug, Clone, Default)]
struct MediaState {
    session: i64,
    state: String,
    idle_reason: String,
    content: String,
    position: f64,
    duration: Option<f64>,
}

/// What the device last said, kept by the reader.
#[derive(Default)]
struct Heard {
    app: Option<App>,
    media: Option<MediaState>,
    volume: Option<f64>,
    muted: Option<bool>,
    waiting: HashMap<i64, oneshot::Sender<Value>>,
}

struct Conn {
    tx: mpsc::UnboundedSender<Frame>,
    heard: Arc<Mutex<Heard>>,
    alive: Arc<AtomicBool>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Conn {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Conn {
    async fn open(address: &str) -> DriverResult<Conn> {
        let offline = |e: String| DriverError::Offline(e);
        let dial = async {
            let tcp = url_guard::guarded_connect(&format!("https://{address}")).await?;
            let name = ServerName::IpAddress(tcp.peer_addr().map_err(|e| e.to_string())?.ip().into());
            tokio_rustls::TlsConnector::from(TLS.clone()).connect(name, tcp).await.map_err(|e| e.to_string())
        };
        let tls = tokio::time::timeout(CONNECT_TIMEOUT, dial).await.map_err(|_| offline("timed out".into()))?.map_err(offline)?;
        let (mut read, mut write) = tokio::io::split(tls);
        let (tx, mut rx) = mpsc::unbounded_channel::<Frame>();
        let heard = Arc::new(Mutex::new(Heard::default()));
        let alive = Arc::new(AtomicBool::new(true));
        let (task_heard, task_alive, task_tx) = (heard.clone(), alive.clone(), tx.clone());
        let task = tokio::spawn(async move {
            let started = Instant::now();
            let seen = AtomicU64::new(0);
            let reader = async {
                while let Ok(frame) = Frame::read(&mut read).await {
                    seen.store(started.elapsed().as_millis() as u64, Ordering::Relaxed);
                    if !hear(&task_heard, &task_tx, frame) {
                        break;
                    }
                }
            };
            let writer = async {
                let mut ping = tokio::time::interval(PING_EVERY);
                loop {
                    let frame = tokio::select! {
                        f = rx.recv() => match f { Some(f) => f, None => break },
                        _ = ping.tick() => {
                            let silent = started.elapsed().as_millis() as u64 - seen.load(Ordering::Relaxed);
                            if silent > DEAD_AFTER.as_millis() as u64 {
                                break;
                            }
                            message(PLATFORM, NS_HEARTBEAT, &json!({ "type": "PING" }))
                        }
                    };
                    match tokio::time::timeout(REPLY_TIMEOUT, write.write_all(&frame.encode())).await {
                        Ok(Ok(())) if write.flush().await.is_ok() => {}
                        _ => break,
                    }
                }
            };
            tokio::select! { _ = reader => {}, _ = writer => {} }
            task_alive.store(false, Ordering::Relaxed);
            // Nobody will be answered any more.
            task_heard.lock().unwrap().waiting.clear();
        });
        let conn = Conn { tx, heard, alive, task };
        conn.send(PLATFORM, NS_CONNECTION, &json!({ "type": "CONNECT", "origin": {} }))?;
        Ok(conn)
    }

    fn send(&self, to: &str, namespace: &str, payload: &Value) -> DriverResult<()> {
        if !self.alive.load(Ordering::Relaxed) || self.tx.send(message(to, namespace, payload)).is_err() {
            return Err(DriverError::Offline("connection closed".into()));
        }
        Ok(())
    }

    /// Send a request and wait for its reply.
    async fn ask(&self, to: &str, namespace: &str, mut payload: Value, timeout: Duration) -> DriverResult<Value> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed) as i64 & 0x7fff_ffff;
        payload["requestId"] = json!(id);
        let (tx, rx) = oneshot::channel();
        self.heard.lock().unwrap().waiting.insert(id, tx);
        self.send(to, namespace, &payload)?;
        let reply = tokio::time::timeout(timeout, rx).await;
        self.heard.lock().unwrap().waiting.remove(&id);
        let reply = match reply {
            Ok(Ok(reply)) => reply,
            Ok(Err(_)) => return Err(DriverError::Offline("connection closed".into())),
            Err(_) => return Err(DriverError::Offline("timed out".into())),
        };
        match reply["type"].as_str().unwrap_or_default() {
            t @ ("LAUNCH_ERROR" | "LOAD_FAILED" | "LOAD_CANCELLED" | "INVALID_REQUEST" | "INVALID_PLAYER_STATE" | "ERROR") => {
                let reason = clean_text(reply["reason"].as_str().unwrap_or_default(), 64);
                Err(DriverError::Refused(format!("{t} {reason}").trim().to_string()))
            }
            _ => Ok(reply),
        }
    }
}

fn message(to: &str, namespace: &str, payload: &Value) -> Frame {
    Frame { source: SENDER.into(), destination: to.into(), namespace: namespace.into(), payload: payload.to_string() }
}

/// Take in one frame. False when the device closed the connection.
fn hear(heard: &Mutex<Heard>, tx: &mpsc::UnboundedSender<Frame>, frame: Frame) -> bool {
    let Ok(v) = serde_json::from_str::<Value>(&frame.payload) else { return true };
    let kind = v["type"].as_str().unwrap_or_default();
    let mut h = heard.lock().unwrap();
    match (frame.namespace.as_str(), kind) {
        (NS_HEARTBEAT, "PING") => {
            let _ = tx.send(message(&frame.source, NS_HEARTBEAT, &json!({ "type": "PONG" })));
        }
        (NS_CONNECTION, "CLOSE") => {
            if frame.source == PLATFORM {
                return false;
            }
            if h.app.as_ref().is_some_and(|a| a.transport == frame.source) {
                h.app = None;
            }
        }
        (NS_RECEIVER, "RECEIVER_STATUS") => {
            let status = &v["status"];
            h.app = status["applications"].get(0).map(|a| {
                let text = |k: &str| a[k].as_str().unwrap_or_default().to_string();
                App { id: text("appId"), session: text("sessionId"), transport: text("transportId"), idle_screen: a["isIdleScreen"] == true || a["appId"] == BACKDROP }
            });
            if let Some(level) = status["volume"]["level"].as_f64() {
                h.volume = Some((level * 100.0).clamp(0.0, 100.0));
            }
            if let Some(muted) = status["volume"]["muted"].as_bool() {
                h.muted = Some(muted);
            }
        }
        (NS_MEDIA, "MEDIA_STATUS") => match v["status"].get(0) {
            Some(s) => {
                let session = s["mediaSessionId"].as_i64().unwrap_or_default();
                // A status only carries what changed about the media.
                let mut m = h.media.take().filter(|m| m.session == session).unwrap_or_default();
                m.session = session;
                // The next one loading is told beside the end of the one before.
                let loading = s["extendedStatus"]["playerState"] == "LOADING";
                m.state = if loading { "LOADING" } else { s["playerState"].as_str().unwrap_or_default() }.to_string();
                m.idle_reason = s["idleReason"].as_str().unwrap_or_default().to_string();
                if let Some(content) = s["media"]["contentId"].as_str() {
                    m.content = content.to_string();
                }
                if let Some(d) = s["media"]["duration"].as_f64().filter(|d| d.is_finite() && *d > 0.0) {
                    m.duration = Some(d);
                }
                if let Some(t) = s["currentTime"].as_f64().filter(|t| t.is_finite() && *t >= 0.0) {
                    m.position = t;
                }
                h.media = Some(m);
            }
            // Nothing loaded. How the last episode ended is worth keeping.
            None => {
                if h.media.as_ref().is_some_and(|m| m.state != "IDLE") {
                    h.media = None;
                }
            }
        },
        _ => {}
    }
    if let Some(waiting) = v["requestId"].as_i64().and_then(|id| h.waiting.remove(&id)) {
        let _ = waiting.send(v);
    }
    true
}

// ---------------------------------------------------------------------------------------------
// Driver
// ---------------------------------------------------------------------------------------------

pub struct Chromecast {
    conn: Conn,
    ours: Option<Content>,
    app_session: Option<String>,
    /// The transport this connection introduced itself to.
    joined: String,
}

impl Chromecast {
    pub async fn connect(address: &str) -> DriverResult<Self> {
        let conn = Conn::open(address).await?;
        let mut cast = Self { conn, ours: None, app_session: None, joined: String::new() };
        cast.receiver_status().await?;
        Ok(cast)
    }

    async fn receiver_status(&mut self) -> DriverResult<Option<App>> {
        self.conn.ask(PLATFORM, NS_RECEIVER, json!({ "type": "GET_STATUS" }), REPLY_TIMEOUT).await?;
        Ok(self.conn.heard.lock().unwrap().app.clone())
    }

    fn join(&mut self, app: &App) -> DriverResult<()> {
        if self.joined != app.transport {
            self.conn.send(&app.transport, NS_CONNECTION, &json!({ "type": "CONNECT", "origin": {} }))?;
            self.joined = app.transport.clone();
        }
        Ok(())
    }

    /// The app this session runs in, if it's still there.
    fn app(&self) -> Option<App> {
        let app = self.conn.heard.lock().unwrap().app.clone()?;
        (Some(&app.session) == self.app_session.as_ref()).then_some(app)
    }

    async fn media(&mut self, mut payload: Value) -> DriverResult<()> {
        let app = self.app().ok_or_else(|| DriverError::Refused("nothing is playing".into()))?;
        self.join(&app)?;
        let session = self.conn.heard.lock().unwrap().media.as_ref().map(|m| m.session);
        let session = session.ok_or_else(|| DriverError::Refused("nothing is playing".into()))?;
        payload["mediaSessionId"] = json!(session);
        self.conn.ask(&app.transport, NS_MEDIA, payload, REPLY_TIMEOUT).await.map(drop)
    }

    async fn volume(&mut self, volume: Value) -> DriverResult<()> {
        self.conn.ask(PLATFORM, NS_RECEIVER, json!({ "type": "SET_VOLUME", "volume": volume }), REPLY_TIMEOUT).await.map(drop)
    }
}

fn media_json(media: &Media) -> Value {
    let mut metadata = json!({ "metadataType": 0, "title": media.title, "subtitle": media.subtitle });
    if let Some(art) = &media.artwork {
        metadata["images"] = json!([{ "url": art }]);
    }
    let mut m = json!({ "contentId": media.content.url, "contentUrl": media.content.url, "contentType": media.content_type, "streamType": "BUFFERED", "metadata": metadata });
    if media.duration > 0.0 {
        m["duration"] = json!(media.duration);
    }
    m
}

#[async_trait::async_trait]
impl Driver for Chromecast {
    async fn status(&mut self) -> DriverResult<Status> {
        let running = self.receiver_status().await?;
        let app = self.app();
        if let Some(app) = &app {
            self.join(app)?;
            self.conn.ask(&app.transport, NS_MEDIA, json!({ "type": "GET_STATUS" }), REPLY_TIMEOUT).await?;
        }
        let h = self.conn.heard.lock().unwrap();
        let media = h.media.as_ref();
        let ours = |m: &MediaState| self.ours.as_ref().is_some_and(|o| m.content.is_empty() || o.matches(&m.content));
        let doing = match (&self.ours, &app, media) {
            (Some(_), Some(_), Some(m)) if ours(m) => Doing::Ours(match (m.state.as_str(), m.idle_reason.as_str()) {
                ("PLAYING", _) => Play::Playing,
                ("PAUSED", _) => Play::Paused,
                ("BUFFERING" | "LOADING", _) => Play::Buffering,
                (_, "FINISHED") => Play::Finished,
                (_, "ERROR") => Play::Failed,
                _ => Play::Stopped,
            }),
            (Some(_), Some(_), Some(_)) => Doing::Other,
            (Some(_), Some(_), None) => Doing::Ours(Play::Stopped),
            (_, None, _) | (None, _, _) => match running {
                Some(a) if !a.idle_screen && !a.id.is_empty() => Doing::Other,
                _ if self.ours.is_some() => Doing::Ours(Play::Stopped),
                _ => Doing::Nothing,
            },
        };
        let playing = matches!(doing, Doing::Ours(_));
        Ok(Status {
            doing,
            position: media.filter(|m| playing && m.state != "IDLE").map(|m| m.position),
            duration: media.filter(|_| playing).and_then(|m| m.duration),
            volume: h.volume,
            muted: h.muted,
        })
    }

    async fn load(&mut self, media: &Media) -> DriverResult<()> {
        let running = self.receiver_status().await?;
        if running.is_none_or(|a| a.id != DEFAULT_MEDIA_RECEIVER) {
            self.conn.ask(PLATFORM, NS_RECEIVER, json!({ "type": "LAUNCH", "appId": DEFAULT_MEDIA_RECEIVER }), LAUNCH_TIMEOUT).await?;
        }
        // The app may need a moment before it can be talked to.
        let deadline = Instant::now() + LAUNCH_TIMEOUT;
        let app = loop {
            let app = self.conn.heard.lock().unwrap().app.clone();
            match app {
                Some(a) if a.id == DEFAULT_MEDIA_RECEIVER && !a.transport.is_empty() => break a,
                _ if Instant::now() > deadline => return Err(DriverError::Refused("the player didn't start".into())),
                _ => tokio::time::sleep(Duration::from_millis(200)).await,
            }
            self.receiver_status().await?;
        };
        self.app_session = Some(app.session.clone());
        self.join(&app)?;
        self.ours = Some(media.content.clone());
        self.conn.heard.lock().unwrap().media = None;
        let speed = media.speed.clamp(*CAST_SPEEDS.start(), *CAST_SPEEDS.end());
        let load = json!({
            "type": "LOAD",
            "sessionId": app.session,
            "media": media_json(media),
            "autoplay": true,
            "currentTime": media.position,
            "playbackRate": speed,
        });
        self.conn.ask(&app.transport, NS_MEDIA, load, LOAD_TIMEOUT).await?;
        // Older receivers ignore the rate in LOAD.
        if (speed - 1.0).abs() > 0.001 {
            if let Err(e) = self.set_speed(speed).await {
                tracing::debug!("Cast device keeps normal speed: {e}");
            }
        }
        Ok(())
    }

    async fn play(&mut self) -> DriverResult<()> {
        self.media(json!({ "type": "PLAY" })).await
    }

    async fn pause(&mut self) -> DriverResult<()> {
        self.media(json!({ "type": "PAUSE" })).await
    }

    async fn stop(&mut self) -> DriverResult<()> {
        let app = self.app();
        self.ours = None;
        self.app_session = None;
        if let Some(app) = app {
            self.conn.ask(PLATFORM, NS_RECEIVER, json!({ "type": "STOP", "sessionId": app.session }), REPLY_TIMEOUT).await?;
        }
        Ok(())
    }

    async fn seek(&mut self, position: f64) -> DriverResult<()> {
        self.media(json!({ "type": "SEEK", "currentTime": position.max(0.0) })).await
    }

    async fn set_volume(&mut self, percent: f64) -> DriverResult<()> {
        self.volume(json!({ "level": (percent / 100.0).clamp(0.0, 1.0) })).await
    }

    async fn set_muted(&mut self, muted: bool) -> DriverResult<()> {
        self.volume(json!({ "muted": muted })).await
    }

    async fn set_speed(&mut self, speed: f64) -> DriverResult<()> {
        let speed = speed.clamp(*CAST_SPEEDS.start(), *CAST_SPEEDS.end());
        self.media(json!({ "type": "SET_PLAYBACK_RATE", "playbackRate": speed })).await
    }

    fn adopt(&mut self, content: Content, app_session: Option<String>) {
        self.ours = Some(content);
        self.app_session = app_session;
    }

    fn app_session(&self) -> Option<String> {
        self.app_session.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        let f = message("receiver-0", NS_RECEIVER, &json!({ "type": "GET_STATUS", "text": "é".repeat(100) }));
        let bytes = f.encode();
        assert_eq!(u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize, bytes.len() - 4);
        assert_eq!(Frame::decode(&bytes[4..]), Some(f));
    }

    #[test]
    fn malformed_frames_are_refused() {
        // A length past the end, a varint that never ends, a group, invalid UTF-8.
        for bad in [&[0x12u8, 0x7f, b'x'][..], &[0xff; 12][..], &[0x0b][..], &[0x12, 0x01, 0xff][..], &[0x12, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f][..]] {
            assert_eq!(Frame::decode(bad), None, "{bad:?}");
        }
    }

    #[tokio::test]
    async fn oversized_frames_are_not_read() {
        let mut data: &[u8] = &[0x7f, 0xff, 0xff, 0xff, 0, 0];
        assert!(Frame::read(&mut data).await.is_err());
    }

    #[test]
    fn the_end_of_an_episode_survives_an_empty_status() {
        let heard = Mutex::new(Heard::default());
        let (tx, _rx) = mpsc::unbounded_channel();
        let say = |v: Value| hear(&heard, &tx, Frame { source: "app".into(), destination: SENDER.into(), namespace: NS_MEDIA.into(), payload: v.to_string() });
        say(json!({ "type": "MEDIA_STATUS", "status": [{ "mediaSessionId": 1, "playerState": "PLAYING", "currentTime": 5, "media": { "contentId": "u", "duration": 60 } }] }));
        say(json!({ "type": "MEDIA_STATUS", "status": [{ "mediaSessionId": 1, "playerState": "IDLE", "idleReason": "FINISHED" }] }));
        say(json!({ "type": "MEDIA_STATUS", "status": [] }));
        let h = heard.lock().unwrap();
        let m = h.media.as_ref().unwrap();
        assert_eq!((m.idle_reason.as_str(), m.content.as_str(), m.duration), ("FINISHED", "u", Some(60.0)));
    }
}
