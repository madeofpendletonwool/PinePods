//! Reading `.m3u8` playlists (RFC 8216), as much as playing the sound needs.

use std::time::Duration;

use reqwest::Url;

#[derive(Debug, PartialEq)]
pub enum Playlist {
    /// The same programme in several qualities.
    Variants(Vec<Variant>),
    Media(MediaPlaylist),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Variant {
    pub url: Url,
    pub bandwidth: u64,
    pub audio_only: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MediaPlaylist {
    pub segments: Vec<Segment>,
    /// The number of the first piece listed; a live stream's goes up.
    pub first_number: u64,
    pub target: Duration,
    pub live: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub url: Url,
    pub duration: Duration,
    /// Where in the file the piece is: start and length.
    pub range: Option<(u64, u64)>,
    pub key: Option<Key>,
    /// The fMP4 header the piece needs.
    pub init: Option<(Url, Option<(u64, u64)>)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Key {
    pub url: Url,
    pub iv: Option<u128>,
}

impl MediaPlaylist {
    pub fn duration(&self) -> Duration {
        self.segments.iter().map(|s| s.duration).sum()
    }

    /// The piece playing at `time` and when it starts; the last one past the end.
    pub fn at(&self, time: Duration) -> (usize, Duration) {
        let mut start = Duration::ZERO;
        for (i, segment) in self.segments.iter().enumerate() {
            if time < start + segment.duration || i + 1 == self.segments.len() {
                return (i, start);
            }
            start += segment.duration;
        }
        (0, Duration::ZERO)
    }
}

/// `NAME=value,NAME="quoted, value"` lists.
fn attributes(text: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some((name, after)) = rest.split_once('=') {
        let (value, next) = if let Some(quoted) = after.strip_prefix('"') {
            match quoted.split_once('"') {
                Some((value, next)) => (value, next.trim_start_matches(',')),
                None => (quoted, ""),
            }
        } else {
            after.split_once(',').unwrap_or((after, ""))
        };
        out.push((name.trim(), value.trim()));
        rest = next;
    }
    out
}

fn attribute<'a>(list: &[(&str, &'a str)], name: &str) -> Option<&'a str> {
    list.iter().find(|(n, _)| *n == name).map(|(_, v)| *v)
}

/// `length@start`; without a start it follows the piece before.
fn byte_range(text: &str, follows: u64) -> Option<(u64, u64)> {
    let (length, start) = match text.trim().split_once('@') {
        Some((length, start)) => (length, start.trim().parse().ok()?),
        None => (text.trim(), follows),
    };
    let length: u64 = length.trim().parse().ok()?;
    (length > 0).then_some((start, length))
}

pub fn parse(text: &str, base: &Url) -> Option<Playlist> {
    let text = text.trim_start_matches('\u{feff}');
    if !text.trim_start().starts_with("#EXTM3U") {
        return None;
    }
    if text.contains("#EXT-X-STREAM-INF") {
        return Some(Playlist::Variants(variants(text, base)));
    }
    let mut playlist = MediaPlaylist {
        live: true,
        ..Default::default()
    };
    let mut duration = Duration::ZERO;
    let mut range = None;
    let mut follows = 0u64;
    let mut key = None;
    let mut init = None;
    for line in text.lines().map(str::trim) {
        if let Some(value) = line.strip_prefix("#EXTINF:") {
            let seconds: f64 = value.split(',').next()?.trim().parse().ok()?;
            duration = Duration::try_from_secs_f64(seconds).ok()?;
        } else if let Some(value) = line.strip_prefix("#EXT-X-TARGETDURATION:") {
            playlist.target =
                Duration::try_from_secs_f64(value.trim().parse().unwrap_or(6.0)).ok()?;
        } else if let Some(value) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            playlist.first_number = value.trim().parse().unwrap_or(0);
        } else if line == "#EXT-X-ENDLIST" || line == "#EXT-X-PLAYLIST-TYPE:VOD" {
            playlist.live = false;
        } else if let Some(value) = line.strip_prefix("#EXT-X-BYTERANGE:") {
            range = byte_range(value, follows);
        } else if let Some(value) = line.strip_prefix("#EXT-X-KEY:") {
            let list = attributes(value);
            key = match attribute(&list, "METHOD") {
                Some("AES-128") => Some(Key {
                    url: base.join(attribute(&list, "URI")?).ok()?,
                    iv: attribute(&list, "IV").and_then(|iv| {
                        let hex = iv.trim_start_matches("0x").trim_start_matches("0X");
                        u128::from_str_radix(hex, 16).ok()
                    }),
                }),
                None | Some("NONE") => None,
                // Sample encryption and DRM.
                Some(_) => return None,
            };
        } else if let Some(value) = line.strip_prefix("#EXT-X-MAP:") {
            let list = attributes(value);
            let url = base.join(attribute(&list, "URI")?).ok()?;
            let range = attribute(&list, "BYTERANGE").and_then(|r| byte_range(r, 0));
            init = Some((url, range));
        } else if !line.is_empty() && !line.starts_with('#') {
            let url = base.join(line).ok()?;
            if let Some((start, length)) = range {
                follows = start + length;
            }
            playlist.segments.push(Segment {
                url,
                duration,
                range: range.take(),
                key: key.clone(),
                init: init.clone(),
            });
        }
    }
    Some(Playlist::Media(playlist))
}

fn variants(text: &str, base: &Url) -> Vec<Variant> {
    let mut out = Vec::new();
    let mut described: Option<(u64, bool)> = None;
    for line in text.lines().map(str::trim) {
        if let Some(value) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            let list = attributes(value);
            let codecs = attribute(&list, "CODECS").unwrap_or_default();
            let picture = attribute(&list, "RESOLUTION").is_some()
                || ["avc", "hvc", "hev", "av01", "vp0"]
                    .iter()
                    .any(|c| codecs.contains(c));
            let bandwidth = attribute(&list, "BANDWIDTH")
                .and_then(|b| b.parse().ok())
                .unwrap_or(0);
            described = Some((bandwidth, !picture));
        } else if let Some(value) = line.strip_prefix("#EXT-X-MEDIA:") {
            // Sound kept apart from the picture.
            let list = attributes(value);
            if attribute(&list, "TYPE") == Some("AUDIO")
                && let Some(url) = attribute(&list, "URI").and_then(|u| base.join(u).ok())
            {
                let default = attribute(&list, "DEFAULT") == Some("YES");
                out.push(Variant {
                    url,
                    // The default language before the others.
                    bandwidth: if default { u64::MAX } else { u64::MAX - 1 },
                    audio_only: true,
                });
            }
        } else if !line.is_empty()
            && !line.starts_with('#')
            && let Some((bandwidth, audio_only)) = described.take()
            && let Ok(url) = base.join(line)
        {
            out.push(Variant {
                url,
                bandwidth,
                audio_only,
            });
        }
    }
    out
}

/// The best sound without a picture, else the smallest with one.
pub fn pick(variants: Vec<Variant>) -> Option<Url> {
    variants
        .iter()
        .filter(|v| v.audio_only)
        .max_by_key(|v| v.bandwidth)
        .or_else(|| variants.iter().min_by_key(|v| v.bandwidth))
        .map(|v| v.url.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://radio.example/hls/main.m3u8?token=1").unwrap()
    }

    fn media(text: &str) -> MediaPlaylist {
        match parse(text, &base()) {
            Some(Playlist::Media(playlist)) => playlist,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn reads_a_recording() {
        let playlist = media(
            "#EXTM3U\n#EXT-X-TARGETDURATION:10\n#EXTINF:9.5,Title, with comma\na.ts\n\
             #EXTINF:10,\n/b.ts\n#EXTINF:4.0,\nhttps://cdn.example/c.ts\n#EXT-X-ENDLIST\n",
        );
        assert!(!playlist.live);
        assert_eq!(playlist.duration(), Duration::from_secs_f64(23.5));
        let urls: Vec<_> = playlist.segments.iter().map(|s| s.url.as_str()).collect();
        assert_eq!(
            urls,
            [
                "https://radio.example/hls/a.ts",
                "https://radio.example/b.ts",
                "https://cdn.example/c.ts"
            ]
        );
        let at = |s: f64| playlist.at(Duration::from_secs_f64(s));
        assert_eq!(at(0.0), (0, Duration::ZERO));
        assert_eq!(at(9.5), (1, Duration::from_secs_f64(9.5)));
        assert_eq!(at(99.0), (2, Duration::from_secs_f64(19.5)));
    }

    #[test]
    fn reads_a_station() {
        let playlist = media(
            "#EXTM3U\r\n#EXT-X-TARGETDURATION:6\r\n#EXT-X-MEDIA-SEQUENCE:771\r\n\
             #EXTINF:6,\r\n771.aac\r\n",
        );
        assert!(playlist.live);
        assert_eq!(playlist.first_number, 771);
        assert_eq!(playlist.target, Duration::from_secs(6));
    }

    #[test]
    fn reads_ranges_headers_and_keys() {
        let playlist = media(
            "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\",BYTERANGE=\"720@0\"\n\
             #EXT-X-KEY:METHOD=AES-128,URI=\"key\",IV=0x10\n\
             #EXTINF:4,\n#EXT-X-BYTERANGE:1000@720\nall.mp4\n\
             #EXT-X-KEY:METHOD=NONE\n#EXTINF:4,\n#EXT-X-BYTERANGE:500\nall.mp4\n#EXT-X-ENDLIST",
        );
        let [a, b] = playlist.segments.as_slice() else {
            panic!()
        };
        assert_eq!(a.range, Some((720, 1000)));
        assert_eq!(b.range, Some((1720, 500)));
        assert_eq!(a.key.as_ref().unwrap().iv, Some(16));
        assert!(b.key.is_none());
        assert_eq!(a.init.as_ref().unwrap().1, Some((0, 720)));
    }

    #[test]
    fn picks_the_best_sound() {
        let Some(Playlist::Variants(variants)) = parse(
            "#EXTM3U\n\
             #EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720,CODECS=\"avc1.4d,mp4a.40.2\"\nhd.m3u8\n\
             #EXT-X-STREAM-INF:BANDWIDTH=64000,CODECS=\"mp4a.40.2\"\nlow.m3u8\n\
             #EXT-X-STREAM-INF:BANDWIDTH=128000,CODECS=\"mp4a.40.2\"\nhigh.m3u8\n",
            &base(),
        ) else {
            panic!()
        };
        assert_eq!(
            pick(variants.clone()).unwrap().as_str(),
            "https://radio.example/hls/high.m3u8"
        );
        assert_eq!(pick(variants[..1].to_vec()).unwrap().path(), "/hls/hd.m3u8");
    }

    #[test]
    fn refuses_what_it_cannot_play() {
        assert_eq!(parse("<html></html>", &base()), None);
        assert_eq!(
            parse(
                "#EXTM3U\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://x\"\n#EXTINF:4,\na.ts",
                &base()
            ),
            None
        );
    }
}
