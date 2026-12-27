//! What the server asks of a speaker or TV, whichever protocol it speaks.

use sha2::{Digest, Sha256};

/// Why a device didn't do something.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverError {
    /// It doesn't answer.
    Offline(String),
    /// It answered no.
    Refused(String),
}

impl std::fmt::Display for DriverError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Offline(e) => write!(f, "no answer: {e}"),
            Self::Refused(e) => write!(f, "refused: {e}"),
        }
    }
}

pub type DriverResult<T> = Result<T, DriverError>;

/// Tells our episode from whatever else a device reports playing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Content {
    /// The address the device was given; empty after a restart when it isn't known any more.
    pub url: String,
    /// The hash of the key in it, for links to this server.
    pub token_hash: String,
}

impl Content {
    pub fn matches(&self, reported: &str) -> bool {
        (!self.url.is_empty() && self.url == reported) || key_in(reported).is_some_and(|k| hash_key(k) == self.token_hash)
    }
}

/// The `token` of a link to `/api/data/cast/media/…`.
fn key_in(url: &str) -> Option<&str> {
    let (_, query) = url.split_once("/cast/media/")?.1.split_once("token=")?;
    Some(query.split(['&', '#']).next().unwrap_or_default())
}

pub fn hash_key(key: &str) -> String {
    hex::encode(Sha256::digest(key.as_bytes()))
}

#[derive(Debug, Clone)]
pub struct Media {
    pub content: Content,
    pub content_type: String,
    pub title: String,
    pub subtitle: String,
    pub artwork: Option<String>,
    pub video: bool,
    pub duration: f64,
    pub position: f64,
    pub speed: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Play {
    Playing,
    Paused,
    /// Loading or seeking.
    Buffering,
    /// Played to its end.
    Finished,
    /// Stopped before the end, or the device forgot about it.
    Stopped,
    /// The device couldn't play it.
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Doing {
    Nothing,
    /// Playing something PinePods didn't start.
    Other,
    Ours(Play),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    pub doing: Doing,
    pub position: Option<f64>,
    pub duration: Option<f64>,
    /// 0-100.
    pub volume: Option<f64>,
    pub muted: Option<bool>,
}

#[async_trait::async_trait]
pub trait Driver: Send {
    async fn status(&mut self) -> DriverResult<Status>;
    /// Play `media` from its position.
    async fn load(&mut self, media: &Media) -> DriverResult<()>;
    async fn play(&mut self) -> DriverResult<()>;
    async fn pause(&mut self) -> DriverResult<()>;
    /// Stop and leave the device free.
    async fn stop(&mut self) -> DriverResult<()>;
    async fn seek(&mut self, position: f64) -> DriverResult<()>;
    async fn set_volume(&mut self, percent: f64) -> DriverResult<()>;
    async fn set_muted(&mut self, muted: bool) -> DriverResult<()>;
    async fn set_speed(&mut self, speed: f64) -> DriverResult<()>;
    /// Take control of what an earlier connection loaded.
    fn adopt(&mut self, content: Content, app_session: Option<String>);
    /// The device's own name for the session, needed to adopt it later.
    fn app_session(&self) -> Option<String>;
}

/// The speeds a Cast device plays at.
pub const CAST_SPEEDS: std::ops::RangeInclusive<f64> = 0.5..=2.0;

/// Text from a device or a feed for display: no control characters, not too long.
pub fn clean_text(raw: &str, max: usize) -> String {
    raw.chars().filter(|c| !c.is_control()).take(max).collect::<String>().trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_content_is_recognised_by_its_key() {
        let ours = Content { url: String::new(), token_hash: hash_key("abc") };
        assert!(ours.matches("http://10.0.0.2:8040/api/data/cast/media/1.mp3?token=abc"));
        assert!(ours.matches("http://other:8040/api/data/cast/media/1.mp3?token=abc&x=1"));
        assert!(!ours.matches("http://10.0.0.2:8040/api/data/cast/media/1.mp3?token=abd"));
        assert!(!ours.matches("https://music.example/abc.mp3"));
        assert!(!ours.matches(""));
        let direct = Content { url: "https://cdn.example/1.mp3".into(), token_hash: hash_key("abc") };
        assert!(direct.matches("https://cdn.example/1.mp3"));
        assert!(!direct.matches("https://cdn.example/2.mp3"));
    }

    #[test]
    fn device_text_is_cleaned() {
        assert_eq!(clean_text(" Kit\u{0}chen\n ", 20), "Kitchen");
        assert_eq!(clean_text("abcdef", 3), "abc");
    }
}
