//! What the AI pipeline works on: a podcast episode or a YouTube video. Their transcripts and
//! skip segments share `EpisodeTranscripts` / `EpisodeSkipSegments`, keyed by `EpisodeID` or
//! `VideoID` (exactly one is set).

use std::fmt;

/// Start of the URL the clients use for a generated transcript: `<prefix>[youtube/]<id>`.
pub const INTERNAL_TRANSCRIPT_PREFIX: &str = "pinepods-internal://transcript/";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MediaRef {
    Episode(i32),
    Video(i32),
}

impl MediaRef {
    /// From an id and the API's `is_youtube` flag.
    pub fn new(id: i32, is_youtube: bool) -> Self {
        if is_youtube { Self::Video(id) } else { Self::Episode(id) }
    }

    /// The media an internal transcript URL (see [`INTERNAL_TRANSCRIPT_PREFIX`]) names.
    pub fn from_transcript_url(url: &str) -> Option<Self> {
        let rest = url.strip_prefix(INTERNAL_TRANSCRIPT_PREFIX)?;
        match rest.strip_prefix("youtube/") {
            Some(id) => id.parse().ok().map(Self::Video),
            None => rest.parse().ok().map(Self::Episode),
        }
    }

    pub fn id(self) -> i32 {
        match self {
            Self::Episode(id) | Self::Video(id) => id,
        }
    }

    pub fn is_video(self) -> bool {
        matches!(self, Self::Video(_))
    }

    /// The `EpisodeID` column value: bind it alongside [`Self::video_id`] and match rows with
    /// `(episodeid = $1 OR videoid = $2)`; the NULL one matches nothing.
    pub fn episode_id(self) -> Option<i32> {
        match self {
            Self::Episode(id) => Some(id),
            Self::Video(_) => None,
        }
    }

    /// The `VideoID` column value (see [`Self::episode_id`]).
    pub fn video_id(self) -> Option<i32> {
        match self {
            Self::Video(id) => Some(id),
            Self::Episode(_) => None,
        }
    }

    /// PostgreSQL/SQLite `FROM` body joining the media (`m`) to its subscriptions (`p`), filtered
    /// by `$1` = [`Self::id`].
    pub fn pg_subscriptions(self) -> &'static str {
        match self {
            Self::Episode(_) => r#""Episodes" m JOIN "Podcasts" p ON m.feedid = p.feedid WHERE m.episodeid = $1"#,
            Self::Video(_) => {
                r#""YouTubeVideos" m JOIN "Podcasts" p ON m.podcastid = p.podcastid WHERE m.videoid = $1"#
            }
        }
    }

    /// MySQL counterpart of [`Self::pg_subscriptions`], filtered by `?`.
    pub fn mysql_subscriptions(self) -> &'static str {
        match self {
            Self::Episode(_) => "Episodes m JOIN Podcasts p ON m.FeedID = p.FeedID WHERE m.EpisodeID = ?",
            Self::Video(_) => "YouTubeVideos m JOIN Podcasts p ON m.PodcastID = p.PodcastID WHERE m.VideoID = ?",
        }
    }

    /// PostgreSQL/SQLite table and id column holding the media's `AdsDetected` flag.
    pub fn pg_table(self) -> (&'static str, &'static str) {
        match self {
            Self::Episode(_) => (r#""Episodes""#, "episodeid"),
            Self::Video(_) => (r#""YouTubeVideos""#, "videoid"),
        }
    }

    /// MySQL counterpart of [`Self::pg_table`].
    pub fn mysql_table(self) -> (&'static str, &'static str) {
        match self {
            Self::Episode(_) => ("Episodes", "EpisodeID"),
            Self::Video(_) => ("YouTubeVideos", "VideoID"),
        }
    }
}

impl fmt::Display for MediaRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Episode(id) => write!(f, "episode {}", id),
            Self::Video(id) => write!(f, "video {}", id),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::MediaRef;

    #[test]
    fn columns_follow_the_kind() {
        let ep = MediaRef::new(7, false);
        let video = MediaRef::new(7, true);
        assert_eq!((ep.episode_id(), ep.video_id()), (Some(7), None));
        assert_eq!((video.episode_id(), video.video_id()), (None, Some(7)));
        assert_ne!(ep, video);
        assert!(video.is_video() && !ep.is_video());
        assert_eq!((ep.id(), video.to_string()), (7, "video 7".to_string()));
    }

    #[test]
    fn internal_transcript_urls_name_episodes_or_videos() {
        let parse = MediaRef::from_transcript_url;
        assert_eq!(parse("pinepods-internal://transcript/12"), Some(MediaRef::Episode(12)));
        assert_eq!(parse("pinepods-internal://transcript/youtube/12"), Some(MediaRef::Video(12)));
        for bad in ["pinepods-internal://transcript/youtube/x", "pinepods-internal://transcript/", "https://a/12"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
