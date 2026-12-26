//! An episode's audio as something the decoder can read and seek.
//!
//! Over HTTP it's a [`range_reader`](super::range_reader): playback starts as soon as
//! the first bytes arrive, and seeking past what's downloaded starts a new request at
//! that offset instead of waiting for everything before it.

use std::fs::File;
use std::io::{self, BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::Url;

use super::hls::{self, HlsStream};
use super::range_reader::{self, OpenFailure};
use crate::video::VideoFile;

trait ReadSeek: Read + Seek + Send + Sync {}
impl<T: Read + Seek + Send + Sync> ReadSeek for T {}

/// Why opening failed, and whether trying again might help.
#[derive(Debug, Clone)]
pub struct OpenError {
    pub message: String,
    /// False for answers that won't change, like a 404 or a malformed URL.
    pub retryable: bool,
}

pub struct Media {
    pub reader: MediaReader,
    pub byte_len: Option<u64>,
    pub mime_type: Option<String>,
    /// File extension from the URL, as a format hint for the decoder.
    pub extension: Option<String>,
    /// Set for an HLS stream, which is sought by opening it again elsewhere.
    pub(super) stream: Option<HlsStream>,
    /// The same file again, for its picture.
    pub video: Option<VideoFile>,
    cancel: Option<Box<dyn Fn() + Send + Sync>>,
}

impl Media {
    /// Starts streaming `url`. Returns once the server has answered, before the body
    /// arrives.
    pub async fn open_http(client: &crate::net::Client, url: &str) -> Result<Self, OpenError> {
        let parsed = reqwest::Url::parse(url).map_err(|_| OpenError {
            message: "the episode's audio URL isn't valid".into(),
            retryable: false,
        })?;
        let extension = parsed
            .path_segments()
            .and_then(|mut segments| segments.next_back())
            .and_then(|name| name.rsplit_once('.'))
            .map(|(_, ext)| ext.to_ascii_lowercase())
            .filter(|ext| ext.len() <= 4);
        if hls::is_hls(extension.as_deref(), None) {
            return Self::open_stream(client, parsed).await;
        }

        let opened = range_reader::open(client.clone(), parsed.clone())
            .await
            .map_err(open_error)?;
        let handle = opened.handle;
        // A playlist behind an address that doesn't say so.
        if hls::is_hls(None, opened.mime_type.as_deref()) {
            handle.cancel();
            return Self::open_stream(client, parsed).await;
        }
        let again = opened.reader.again();
        Ok(Self {
            video: Some(VideoFile::new(move || Ok(Box::new(again()?)))),
            reader: MediaReader::new(opened.reader),
            byte_len: opened.len,
            mime_type: opened.mime_type,
            extension,
            stream: None,
            cancel: Some(Box::new(move || handle.cancel())),
        })
    }

    async fn open_stream(client: &crate::net::Client, url: Url) -> Result<Self, OpenError> {
        let stream = HlsStream::open(client, url).await?;
        let (reader, _) = stream.reader(Duration::ZERO);
        let cancel = stream.clone();
        Ok(Self {
            reader: MediaReader::new(reader),
            byte_len: None,
            mime_type: None,
            extension: None,
            stream: Some(stream),
            video: None,
            cancel: Some(Box::new(move || cancel.cancel())),
        })
    }

    /// A stream read from somewhere other than its start.
    pub(super) fn of_stream(reader: MediaReader, stream: HlsStream) -> Self {
        Self {
            reader,
            byte_len: None,
            mime_type: None,
            extension: None,
            stream: Some(stream),
            video: None,
            cancel: None,
        }
    }

    /// A file on this computer, such as a downloaded episode.
    pub fn open_file(path: &Path) -> Result<Self, OpenError> {
        let file = File::open(path).map_err(|e| OpenError {
            message: format!("couldn't open the downloaded episode: {e}"),
            retryable: false,
        })?;
        let again = path.to_path_buf();
        let byte_len = file.metadata().ok().map(|m| m.len());
        let extension = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        Ok(Self {
            video: Some(VideoFile::new(move || Ok(Box::new(File::open(&again)?)))),
            reader: MediaReader::new(BufReader::new(file)),
            byte_len,
            mime_type: None,
            extension,
            stream: None,
            cancel: None,
        })
    }

    /// Audio already in memory.
    pub fn from_bytes(data: Vec<u8>, extension: Option<&str>) -> Self {
        Self {
            byte_len: Some(data.len() as u64),
            reader: MediaReader::new(Cursor::new(data)),
            mime_type: None,
            extension: extension.map(str::to_string),
            stream: None,
            video: None,
            cancel: None,
        }
    }

    /// Stops the background download, so a decoder blocked on it gives up promptly.
    pub fn canceller(&mut self) -> Option<Box<dyn Fn() + Send + Sync>> {
        self.cancel.take()
    }
}

fn open_error(failure: OpenFailure) -> OpenError {
    match failure {
        OpenFailure::Network(err) => OpenError {
            message: format!("couldn't reach the episode audio: {}", err.without_url()),
            retryable: true,
        },
        OpenFailure::Status(status) => OpenError {
            message: format!("the episode audio request failed ({status})"),
            // Server errors are often a restart or an overloaded proxy.
            retryable: status.is_server_error(),
        },
        OpenFailure::Storage(err) => OpenError {
            message: format!("couldn't create a cache file for the episode: {err}"),
            retryable: false,
        },
    }
}

/// Remembers the last I/O error, because the decoder reports a failed read the same
/// way as the end of the file.
pub struct MediaReader {
    inner: Box<dyn ReadSeek>,
    error: Arc<Mutex<Option<String>>>,
}

impl MediaReader {
    pub(super) fn new(inner: impl Read + Seek + Send + Sync + 'static) -> Self {
        Self {
            inner: Box::new(inner),
            error: Arc::default(),
        }
    }

    pub fn error_slot(&self) -> Arc<Mutex<Option<String>>> {
        self.error.clone()
    }

    fn record<T>(&self, result: io::Result<T>) -> io::Result<T> {
        if let Err(err) = &result
            && let Ok(mut slot) = self.error.lock()
        {
            *slot = Some(err.to_string());
        }
        result
    }
}

impl Read for MediaReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let result = self.inner.read(buf);
        self.record(result)
    }
}

impl Seek for MediaReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let result = self.inner.seek(pos);
        self.record(result)
    }
}
