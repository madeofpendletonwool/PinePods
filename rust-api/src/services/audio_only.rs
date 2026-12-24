//! The sound of a downloaded video episode as a file of its own, so listening doesn't transfer the
//! picture. Made on the first request and kept for a while.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};
use tracing::{debug, info, warn};

use crate::error::{AppError, AppResult};

const KEEP: Duration = Duration::from_secs(7 * 24 * 3600);
/// Longest one run of ffmpeg may take.
const TIMEOUT: Duration = Duration::from_secs(20 * 60);
/// Containers ffmpeg may read. Leaves out playlists (HLS, concat), which can point elsewhere.
const FORMATS: &str = "mp3,mov,mp4,m4a,aac,ogg,flac,wav,matroska,webm,mpegts,aiff,caf,asf";

/// Files being made, so requests for the same one wait instead of starting it again.
static MAKING: LazyLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> = LazyLock::new(Default::default);
/// Converting takes a whole core, so only this many at once.
static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

/// The sound of the video at `source`, made now if it isn't there yet.
pub async fn sound_of(source: &Path) -> AppResult<PathBuf> {
    let target = cached_path(source).await?;
    if exists(&target).await {
        return Ok(target);
    }
    let source = source.to_path_buf();
    // On its own task: a player that gives up waiting and asks again finds the work under way.
    tokio::spawn(async move {
        let lock = MAKING.lock().unwrap_or_else(|e| e.into_inner()).entry(target.clone()).or_default().clone();
        let _making = lock.lock().await;
        let result = if exists(&target).await { Ok(()) } else { extract(&source, &target).await };
        MAKING.lock().unwrap_or_else(|e| e.into_inner()).remove(&target);
        result.map(|()| target)
    })
    .await
    .map_err(|e| AppError::internal(format!("Taking out the sound failed: {e}")))?
}

async fn exists(path: &Path) -> bool {
    tokio::fs::try_exists(path).await.unwrap_or(false)
}

/// Named after the file's path, size and date, so a new download gets a new one.
async fn cached_path(source: &Path) -> AppResult<PathBuf> {
    let meta = tokio::fs::metadata(source).await.map_err(|_| AppError::not_found("Episode file not found"))?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let key = Sha256::digest(format!("{}|{}|{}", source.display(), meta.len(), modified).as_bytes());
    Ok(Path::new(&crate::paths::audio_only_dir()).join(format!("{}.m4a", hex::encode(key))))
}

async fn extract(source: &Path, target: &Path) -> AppResult<()> {
    let _slot = SLOTS.acquire().await.map_err(|e| AppError::internal(e.to_string()))?;
    if let Some(dir) = target.parent() {
        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|e| AppError::internal(format!("Creating {} failed: {e}", dir.display())))?;
    }
    let part = target.with_extension("part");
    let started = std::time::Instant::now();
    // Most videos have AAC sound, which only needs copying; the rest is converted.
    let mut result = ffmpeg(source, &part, &["-c:a", "copy"]).await;
    if let Err(e) = &result {
        debug!("Copying the sound of {} failed ({}), converting it", source.display(), e);
        result = ffmpeg(source, &part, &["-c:a", "aac", "-b:a", "128k"]).await;
    }
    if let Err(e) = result {
        let _ = tokio::fs::remove_file(&part).await;
        warn!("Could not take the sound out of {}: {}", source.display(), e);
        return Err(AppError::external_error("This video's sound can't be played on its own"));
    }
    tokio::fs::rename(&part, target)
        .await
        .map_err(|e| AppError::internal(format!("Saving the sound failed: {e}")))?;
    info!("Took the sound out of {} in {:.1}s", source.display(), started.elapsed().as_secs_f64());
    Ok(())
}

async fn ffmpeg(source: &Path, target: &Path, codec: &[&str]) -> Result<(), String> {
    // `file:` keeps a path from being read as another protocol.
    let mut input = std::ffi::OsString::from("file:");
    input.push(source);
    let run = tokio::process::Command::new("ffmpeg")
        .args(["-nostdin", "-hide_banner", "-v", "error", "-y"])
        .args(["-protocol_whitelist", "file", "-format_whitelist", FORMATS, "-i"])
        .arg(input)
        .args(["-map", "0:a:0", "-vn", "-sn", "-dn"])
        .args(codec)
        // The ipod format is MP4 that only takes sound every browser can play.
        .args(["-movflags", "+faststart", "-f", "ipod"])
        .arg(target)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(TIMEOUT, run)
        .await
        .map_err(|_| "ffmpeg took too long".to_string())?
        .map_err(|e| format!("failed to spawn ffmpeg: {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(format!("ffmpeg exited with {}: {}", output.status, stderr.lines().last().unwrap_or("")))
}

/// Delete the files made more than a week ago; they're made again when needed.
pub async fn remove_old() {
    remove_older_than(Path::new(&crate::paths::audio_only_dir()), SystemTime::now() - KEEP).await;
}

async fn remove_older_than(dir: &Path, cutoff: SystemTime) {
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else { return };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let old = entry.metadata().await.ok().and_then(|m| m.modified().ok()).is_some_and(|t| t < cutoff);
        if old {
            if let Err(e) = tokio::fs::remove_file(entry.path()).await {
                warn!("Could not remove {}: {}", entry.path().display(), e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder with a one-second mp4 that has a picture and sound.
    fn folder_with_video(name: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("pinepods-audio-only-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let video = dir.join("video.mp4");
        let made = std::process::Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "color=size=32x32:duration=1"])
            .args(["-f", "lavfi", "-i", "sine=duration=1", "-c:v", "mpeg4", "-c:a", "aac"])
            .arg(&video)
            .status()
            .unwrap();
        assert!(made.success());
        (dir, video)
    }

    #[tokio::test]
    async fn a_video_gives_its_sound() {
        let (dir, video) = folder_with_video("video");
        let target = dir.join("sound.m4a");
        ffmpeg(&video, &target, &["-c:a", "copy"]).await.unwrap();
        assert!(std::fs::metadata(&target).unwrap().len() > 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn playlists_are_not_followed() {
        let (dir, video) = folder_with_video("playlist");
        let path = video.display();
        let lists = [
            format!("#EXTM3U\n#EXT-X-TARGETDURATION:10\n#EXTINF:10,\n{path}\n#EXT-X-ENDLIST\n"),
            // A plain name: ffmpeg itself turns down whole paths here.
            "ffconcat version 1.0\nfile video.mp4\n".to_string(),
        ];
        for list in lists {
            let episode = dir.join("episode.mp4");
            std::fs::write(&episode, &list).unwrap();
            let error = ffmpeg(&episode, &dir.join("sound.m4a"), &["-c:a", "aac"]).await.unwrap_err();
            assert!(!error.contains("spawn"), "{error}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn only_old_files_are_removed() {
        let dir = std::env::temp_dir().join(format!("pinepods-audio-only-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.m4a"), "x").unwrap();
        remove_older_than(&dir, SystemTime::now() - KEEP).await;
        assert!(dir.join("a.m4a").exists());
        remove_older_than(&dir, SystemTime::now() + Duration::from_secs(60)).await;
        assert!(!dir.join("a.m4a").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
