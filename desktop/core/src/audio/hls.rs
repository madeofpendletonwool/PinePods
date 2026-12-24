//! HLS streams (`.m3u8`): a playlist of short pieces, fetched one after another and
//! handed to the decoder as one unbroken stream of audio.
//!
//! A recording lists all its pieces and can be sought by opening the stream again at
//! the piece that covers the time. A live one only lists the last few and is read again
//! as it plays; it has no length and nowhere to seek.

mod playlist;
mod ts;

use std::collections::VecDeque;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::Url;
use reqwest::header::RANGE;
use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use super::media::OpenError;
use crate::net::Client;
use playlist::{MediaPlaylist, Playlist, Segment};
use ts::TsAudio;

/// Pieces fetched ahead of the one being decoded.
const PREFETCH: usize = 3;

/// A live stream starts this many pieces before its newest one, as players do.
const LIVE_EDGE: usize = 3;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// Playlists and keys are small; anything bigger isn't one.
const MAX_PLAYLIST: usize = 8 * 1024 * 1024;
const MAX_SEGMENT: usize = 64 * 1024 * 1024;

/// A live playlist that stays the same this long means the station stopped.
const LIVE_STALE: Duration = Duration::from_secs(60);

pub fn is_hls(extension: Option<&str>, mime_type: Option<&str>) -> bool {
    extension == Some("m3u8")
        || mime_type.is_some_and(|m| {
            matches!(
                m,
                "application/vnd.apple.mpegurl"
                    | "application/x-mpegurl"
                    | "audio/mpegurl"
                    | "audio/x-mpegurl"
            )
        })
}

/// An opened stream, from which readers at any position can be made.
#[derive(Clone)]
pub struct HlsStream {
    inner: Arc<Inner>,
}

struct Inner {
    client: Client,
    url: Url,
    playlist: Mutex<MediaPlaylist>,
    runtime: Handle,
    cancelled: watch::Sender<bool>,
}

impl HlsStream {
    pub async fn open(client: &Client, url: Url) -> Result<Self, OpenError> {
        let mut url = url;
        // A list of renditions, then the pieces of the one picked.
        for _ in 0..3 {
            let text = fetch_playlist(client, &url).await?;
            match playlist::parse(&text, &url).ok_or_else(|| OpenError {
                message: "the stream's playlist isn't valid".into(),
                retryable: false,
            })? {
                Playlist::Variants(variants) => {
                    url = playlist::pick(variants).ok_or_else(|| OpenError {
                        message: "the stream has no audio to play".into(),
                        retryable: false,
                    })?;
                }
                Playlist::Media(playlist) => {
                    return Ok(Self {
                        inner: Arc::new(Inner {
                            client: client.clone(),
                            url,
                            playlist: Mutex::new(playlist),
                            runtime: Handle::current(),
                            cancelled: watch::channel(false).0,
                        }),
                    });
                }
            }
        }
        Err(OpenError {
            message: "the stream's playlists lead nowhere".into(),
            retryable: false,
        })
    }

    pub fn live(&self) -> bool {
        self.lock().live
    }

    /// How long a recording is.
    pub fn duration(&self) -> Option<Duration> {
        let playlist = self.lock();
        (!playlist.live).then(|| playlist.duration())
    }

    /// The audio from the piece that covers `time`, and when that piece starts.
    /// `time` doesn't matter for a live stream.
    pub fn reader(&self, time: Duration) -> (HlsReader, Duration) {
        let playlist = self.lock();
        let (index, start) = if playlist.live {
            (
                playlist.segments.len().saturating_sub(LIVE_EDGE),
                Duration::ZERO,
            )
        } else {
            playlist.at(time)
        };
        let next = playlist.first_number + index as u64;
        drop(playlist);
        (
            HlsReader {
                stream: self.clone(),
                next,
                fetching: VecDeque::new(),
                ts: None,
                init: None,
                ready: Vec::new(),
                position: 0,
                ended: false,
            },
            start,
        )
    }

    pub fn cancel(&self) {
        self.inner.cancelled.send_replace(true);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, MediaPlaylist> {
        self.inner
            .playlist
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Runs `work` from the decoder thread, giving up when the track is dropped.
    fn block_on<T>(&self, work: impl Future<Output = io::Result<T>>) -> io::Result<T> {
        let mut cancelled = self.inner.cancelled.subscribe();
        self.inner.runtime.block_on(async {
            tokio::select! {
                result = work => result,
                _ = cancelled.wait_for(|c| *c) => {
                    Err(io::Error::new(io::ErrorKind::ConnectionAborted, "stream cancelled"))
                }
            }
        })
    }

    /// The piece numbered `number`, waiting for a live stream to reach it. The number
    /// moves on if the station no longer offers that one. `None` at the end.
    async fn segment(&self, number: u64) -> io::Result<Option<(u64, Segment)>> {
        let mut unchanged = Duration::ZERO;
        loop {
            let wait = {
                let playlist = self.lock();
                let number = number.max(playlist.first_number);
                let index = (number - playlist.first_number) as usize;
                if let Some(segment) = playlist.segments.get(index) {
                    return Ok(Some((number, segment.clone())));
                }
                if !playlist.live {
                    return Ok(None);
                }
                playlist.target.max(Duration::from_secs(1)) / 2
            };
            tokio::time::sleep(wait).await;
            let text = fetch_playlist(&self.inner.client, &self.inner.url)
                .await
                .map_err(|e| io::Error::other(e.message))?;
            let Some(Playlist::Media(fresh)) = playlist::parse(&text, &self.inner.url) else {
                return Err(io::Error::other("the stream's playlist isn't valid"));
            };
            let restarted_at = {
                let mut current = self.lock();
                if fresh.first_number == current.first_number
                    && fresh.segments.len() == current.segments.len()
                    && fresh.live
                {
                    unchanged += wait;
                    if unchanged >= LIVE_STALE {
                        return Err(io::Error::other("the station stopped sending"));
                    }
                } else {
                    unchanged = Duration::ZERO;
                }
                // A station that started over counts from the top again.
                let restarted =
                    fresh.first_number + (fresh.segments.len() as u64) < current.first_number;
                *current = fresh;
                restarted.then(|| current.first_number + current.segments.len() as u64)
            };
            if let Some(newest) = restarted_at {
                return Box::pin(self.segment(newest.saturating_sub(LIVE_EDGE as u64))).await;
            }
        }
    }
}

async fn fetch_playlist(client: &Client, url: &Url) -> Result<String, OpenError> {
    let response = client
        .get(url.clone())
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .map_err(|e| OpenError {
            message: format!("couldn't reach the stream: {}", e.without_url()),
            retryable: true,
        })?;
    let status = response.status();
    if !status.is_success() {
        return Err(OpenError {
            message: format!("the stream request failed ({status})"),
            retryable: status.is_server_error(),
        });
    }
    let bytes = read_body(response, MAX_PLAYLIST)
        .await
        .map_err(|e| OpenError {
            message: e.to_string(),
            retryable: true,
        })?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

async fn read_body(mut response: reqwest::Response, max: usize) -> io::Result<Vec<u8>> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| io::Error::other(format!("lost the stream: {}", e.without_url())))?
    {
        if body.len() + chunk.len() > max {
            return Err(io::Error::other("the stream sent more than it should"));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// One request, tried again once: pieces are short and a station moves on quickly.
async fn fetch(client: &Client, url: &Url, range: Option<(u64, u64)>) -> io::Result<Vec<u8>> {
    let mut last = None;
    for attempt in 0..2 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(600)).await;
        }
        let mut request = client.get(url.clone()).timeout(REQUEST_TIMEOUT);
        if let Some((start, length)) = range {
            request = request.header(RANGE, format!("bytes={start}-{}", start + length - 1));
        }
        match request.send().await {
            Ok(response) if response.status().is_success() => {
                let partial = response.status() == reqwest::StatusCode::PARTIAL_CONTENT;
                match read_body(response, MAX_SEGMENT).await {
                    Ok(body) => {
                        return Ok(match range {
                            // The whole file came back instead of the part.
                            Some((start, length)) if !partial => body
                                .into_iter()
                                .skip(start as usize)
                                .take(length as usize)
                                .collect(),
                            _ => body,
                        });
                    }
                    Err(e) => last = Some(e),
                }
            }
            Ok(response) => {
                last = Some(io::Error::other(format!(
                    "the stream request failed ({})",
                    response.status()
                )));
            }
            Err(e) => {
                last = Some(io::Error::other(format!(
                    "couldn't reach the stream: {}",
                    e.without_url()
                )));
            }
        }
    }
    Err(last.unwrap_or_else(|| io::Error::other("the stream request failed")))
}

async fn fetch_segment(client: Client, number: u64, segment: Segment) -> io::Result<Fetched> {
    let mut data = fetch(&client, &segment.url, segment.range).await?;
    if let Some(key) = &segment.key {
        let secret = fetch(&client, &key.url, None).await?;
        data = decrypt(data, &secret, key.iv.unwrap_or(u128::from(number)))?;
    }
    let init = match &segment.init {
        Some((url, range)) => Some(fetch(&client, url, *range).await?),
        None => None,
    };
    Ok(Fetched { data, init })
}

/// AES-128 in CBC mode, the only whole-piece encryption HLS has.
fn decrypt(mut data: Vec<u8>, key: &[u8], iv: u128) -> io::Result<Vec<u8>> {
    use aes::cipher::{BlockModeDecrypt as _, KeyIvInit as _, block_padding::Pkcs7};
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "couldn't decrypt the stream");
    let cipher = cbc::Decryptor::<aes::Aes128>::new_from_slices(key, &iv.to_be_bytes())
        .map_err(|_| bad())?;
    let length = cipher
        .decrypt_padded::<Pkcs7>(&mut data)
        .map_err(|_| bad())?
        .len();
    data.truncate(length);
    Ok(data)
}

struct Fetched {
    data: Vec<u8>,
    init: Option<Vec<u8>>,
}

/// The stream's audio from one piece on, read on the decoder thread.
pub struct HlsReader {
    stream: HlsStream,
    /// The number of the next piece to ask for.
    next: u64,
    fetching: VecDeque<JoinHandle<io::Result<Fetched>>>,
    ts: Option<TsAudio>,
    /// The fMP4 header last handed on; repeated only when it changes.
    init: Option<Vec<u8>>,
    ready: Vec<u8>,
    position: usize,
    ended: bool,
}

impl HlsReader {
    fn refill(&mut self) -> io::Result<()> {
        while self.position >= self.ready.len() && !self.ended {
            self.position = 0;
            self.ready.clear();
            self.prefetch()?;
            let Some(task) = self.fetching.pop_front() else {
                self.ended = true;
                return Ok(());
            };
            let fetched = self
                .stream
                .clone()
                .block_on(async { task.await.map_err(io::Error::other)? });
            let fetched = match fetched {
                Ok(fetched) => fetched,
                // One lost piece of a station is a hiccup, not the end.
                Err(e) if self.stream.live() && e.kind() != io::ErrorKind::ConnectionAborted => {
                    tracing::debug!("skipped a piece of the stream: {e}");
                    continue;
                }
                Err(e) => return Err(e),
            };
            self.take(fetched);
        }
        Ok(())
    }

    /// Keeps the next few pieces on their way. Only the first is worth waiting for.
    fn prefetch(&mut self) -> io::Result<()> {
        while self.fetching.len() < PREFETCH {
            let known = {
                let playlist = self.stream.lock();
                self.next >= playlist.first_number
                    && ((self.next - playlist.first_number) as usize) < playlist.segments.len()
            };
            if !known && !self.fetching.is_empty() {
                break;
            }
            let stream = self.stream.clone();
            let found = stream.block_on(stream.segment(self.next))?;
            let Some((number, segment)) = found else {
                break;
            };
            // A station that started over counts from a lower number.
            self.next = number + 1;
            let client = self.stream.inner.client.clone();
            self.fetching.push_back(
                self.stream
                    .inner
                    .runtime
                    .spawn(fetch_segment(client, number, segment)),
            );
        }
        Ok(())
    }

    fn take(&mut self, fetched: Fetched) {
        if let Some(init) = fetched.init {
            if self.init.as_ref() != Some(&init) {
                self.ready.extend_from_slice(&init);
                self.init = Some(init);
            }
            self.ready.extend_from_slice(&fetched.data);
        } else if ts::is_ts(&fetched.data) {
            let ts = self.ts.get_or_insert_with(TsAudio::default);
            ts.read(&fetched.data, &mut self.ready);
        } else {
            // Bare AAC or MP3, with a timestamp in an ID3 tag in front.
            self.ready.extend_from_slice(ts::after_id3(&fetched.data));
        }
    }
}

impl Drop for HlsReader {
    fn drop(&mut self) {
        for task in &self.fetching {
            task.abort();
        }
    }
}

impl Read for HlsReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.refill()?;
        let left = &self.ready[self.position..];
        let n = left.len().min(buf.len());
        buf[..n].copy_from_slice(&left[..n]);
        self.position += n;
        Ok(n)
    }
}

impl Seek for HlsReader {
    fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "a stream only goes forward",
        ))
    }
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::audio::media::Media;
    use crate::audio::skip::SkipPlan;
    use crate::audio::track::{Track, TrackEvent, TrackOptions};

    async fn serve(server: &MockServer, at: &str, body: &[u8]) {
        Mock::given(method("GET"))
            .and(path(at))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
            .mount(server)
            .await;
    }

    async fn recording() -> MockServer {
        let server = MockServer::start().await;
        serve(
            &server,
            "/tone.m3u8",
            include_bytes!("hls/testdata/tone.m3u8"),
        )
        .await;
        serve(
            &server,
            "/tone0.ts",
            include_bytes!("hls/testdata/tone0.ts"),
        )
        .await;
        serve(
            &server,
            "/tone1.ts",
            include_bytes!("hls/testdata/tone1.ts"),
        )
        .await;
        serve(
            &server,
            "/tone2.ts",
            include_bytes!("hls/testdata/tone2.ts"),
        )
        .await;
        serve(
            &server,
            "/tone3.ts",
            include_bytes!("hls/testdata/tone3.ts"),
        )
        .await;
        server
    }

    /// Plays a stream from `start` and returns the seconds of sound that came out.
    fn listen(media: Media, start: f64) -> f64 {
        let (tx, events) = std::sync::mpsc::channel();
        let options = TrackOptions {
            start: Duration::from_secs_f64(start),
            speed: 1.0,
            skips: SkipPlan::default(),
        };
        let track = Track::spawn(media, options, move |e| {
            let _ = tx.send(e);
        });
        let ready = events.recv_timeout(Duration::from_secs(10)).unwrap();
        let TrackEvent::Ready {
            channels,
            sample_rate,
            duration,
            live,
        } = ready
        else {
            panic!("{ready:?}");
        };
        assert!(!live);
        assert!((duration.unwrap().as_secs_f64() - 6.0).abs() < 0.2);
        let mut source = track.source(channels, sample_rate);
        let mut heard = 0usize;
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let mut quiet = 0;
        while !track.drained() {
            assert!(std::time::Instant::now() < deadline, "timed out");
            if source.next().unwrap().abs() > 0.001 {
                heard += 1;
                quiet = 0;
            } else {
                quiet += 1;
                if quiet > 50 {
                    std::thread::sleep(Duration::from_micros(50));
                }
            }
        }
        heard as f64 / f64::from(sample_rate.get()) / f64::from(channels.get())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn plays_a_recording_whole_and_from_the_middle() {
        let server = recording().await;
        for (start, expected) in [(0.0, 6.0), (4.5, 1.5)] {
            let media = Media::open_http(
                &crate::api::http::build_media_client().unwrap(),
                &format!("{}/tone.m3u8", server.uri()),
            )
            .await
            .unwrap();
            let heard = tokio::task::spawn_blocking(move || listen(media, start))
                .await
                .unwrap();
            assert!((heard - expected).abs() < 0.3, "{heard} from {start}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_station_is_read_again_as_it_goes() {
        let server = MockServer::start().await;
        let list = |first: u64, end: bool| {
            let mut text =
                format!("#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXT-X-MEDIA-SEQUENCE:{first}\n");
            for n in first..first + 4 {
                text += &format!("#EXTINF:1,\n{n}.aac\n");
            }
            if end {
                text += "#EXT-X-ENDLIST\n";
            }
            text
        };
        Mock::given(path("/live.m3u8"))
            .respond_with(ResponseTemplate::new(200).set_body_string(list(10, false)))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        serve(&server, "/live.m3u8", list(12, true).as_bytes()).await;
        for n in 10..16 {
            // One lost piece shouldn't stop it.
            if n != 12 {
                serve(&server, &format!("/{n}.aac"), format!("<{n}>").as_bytes()).await;
            }
        }
        let url = Url::parse(&format!("{}/live.m3u8", server.uri())).unwrap();
        let stream = HlsStream::open(&crate::api::http::build_media_client().unwrap(), url)
            .await
            .unwrap();
        assert!(stream.live());
        assert_eq!(stream.duration(), None);
        let text = tokio::task::spawn_blocking(move || {
            let mut text = String::new();
            stream
                .reader(Duration::ZERO)
                .0
                .read_to_string(&mut text)
                .unwrap();
            text
        })
        .await
        .unwrap();
        assert_eq!(text, "<11><13><14><15>");
    }

    #[test]
    fn knows_a_stream_by_name_or_type() {
        assert!(is_hls(Some("m3u8"), None));
        assert!(is_hls(None, Some("application/vnd.apple.mpegurl")));
        assert!(!is_hls(Some("mp3"), Some("audio/mpeg")));
    }

    #[test]
    fn decrypts_a_piece() {
        // openssl enc -aes-128-cbc of "hello, listeners" with key 00..0f, iv 1.
        use aes::cipher::{BlockModeEncrypt as _, KeyIvInit as _, block_padding::Pkcs7};
        let key: Vec<u8> = (0..16).collect();
        let text = b"hello, listeners";
        let mut buffer = [0u8; 32];
        buffer[..16].copy_from_slice(text);
        let sealed = cbc::Encryptor::<aes::Aes128>::new_from_slices(&key, &1u128.to_be_bytes())
            .unwrap()
            .encrypt_padded::<Pkcs7>(&mut buffer, 16)
            .unwrap()
            .to_vec();
        assert_eq!(decrypt(sealed.clone(), &key, 1).unwrap(), text);
        assert!(decrypt(sealed, &key[..8], 1).is_err());
    }
}
