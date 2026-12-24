//! How ffmpeg may read an episode's file. What a feed sends isn't always what it claims to be, and
//! ffmpeg goes by the contents: a playlist could make it open other files or addresses.

use std::ffi::OsString;
use std::path::Path;

/// Goes before the input. The formats leave out playlists (HLS, concat).
pub const EPISODE_FILE: [&str; 4] = [
    "-protocol_whitelist",
    "file",
    "-format_whitelist",
    "mp3,mov,mp4,m4a,aac,ogg,flac,wav,matroska,webm,mpegts,aiff,caf,asf",
];

/// The value for `-i`. `file:` keeps a path from being read as another protocol.
pub fn input(path: &Path) -> OsString {
    let mut input = OsString::from("file:");
    input.push(path);
    input
}

#[cfg(test)]
mod tests {
    use crate::services::{audio_processing::detect_silence, transcription_openai::audio::decode_pcm};

    #[tokio::test]
    async fn analysing_an_episode_does_not_follow_playlists() {
        let dir = std::env::temp_dir().join(format!("pinepods-ffmpeg-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["sound.mp3", "sound.m4a", "sound.ogg", "sound.flac", "sound.wav", "sound.aac", "sound.opus"] {
            let sound = dir.join(name);
            let made = std::process::Command::new("ffmpeg")
                .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=duration=1"])
                .args(if name.ends_with(".ogg") { &["-c:a", "flac"][..] } else { &[] })
                .arg(&sound)
                .status()
                .unwrap();
            assert!(made.success(), "{name}");
            let sound = sound.to_str().unwrap();
            assert!(!decode_pcm(sound).await.unwrap().is_empty(), "{name}");
            detect_silence(sound, 2).await.unwrap();
        }
        let list = dir.join("episode.mp3");
        std::fs::write(&list, "ffconcat version 1.0\nfile sound.mp3\n").unwrap();
        let list = list.to_str().unwrap();
        assert!(decode_pcm(list).await.is_err());
        assert!(detect_silence(list, 2).await.is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
