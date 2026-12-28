//! A highlight as an audio file, cut on demand. Only clips are kept, see [`super::clips`].
//!
//! The audio comes from a server copy when there is one: a file that doesn't change, so the times
//! match. Otherwise the episode is fetched from the feed to a temp file first; ffmpeg is never
//! given a URL.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Semaphore;
use tracing::warn;

use crate::database::dialect::dialect_match;
use crate::database::listening_notes::{ListeningNote, NoteItem};
use crate::database::DatabasePool;
use crate::error::{AppError, AppResult};
use crate::services::{audio_processing, http, url_guard};
#[allow(unused_imports)]
use sqlx::Row;

/// Longest highlight that can be exported, in seconds.
pub const MAX_SECONDS: f64 = 600.0;
/// Largest episode fetched to cut a highlight from.
const MAX_REMOTE_BYTES: u64 = 1024 * 1024 * 1024;
/// How long one export may take in all; nginx gives up after 300 seconds.
const TIMEOUT: Duration = Duration::from_secs(280);
/// How long a request waits for one of the slots.
const QUEUE_TIMEOUT: Duration = Duration::from_secs(20);
/// Temp files older than this were left by a server that stopped mid-export.
const STALE: Duration = Duration::from_secs(3600);

/// Exports running at once, server-wide.
static SLOTS: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(2));

/// A file deleted when dropped, including when the request is cancelled.
struct TempAudio(PathBuf);

impl Drop for TempAudio {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_file(&self.0) {
            if e.kind() != std::io::ErrorKind::NotFound {
                warn!("Could not remove {}: {}", self.0.display(), e);
            }
        }
    }
}

enum Source {
    Server(PathBuf),
    Fetched(TempAudio),
}

impl Source {
    fn path(&self) -> &Path {
        match self {
            Source::Server(path) => path,
            Source::Fetched(temp) => &temp.0,
        }
    }
}

/// A highlight's MP3.
pub struct Cut {
    pub audio: Vec<u8>,
    /// Cut from a file on the server, so cutting it again gives the same.
    pub from_server: bool,
}

/// The highlight as MP3. The caller has checked the note is the user's.
pub async fn cut(db: &DatabasePool, user_id: i32, note: &ListeningNote) -> AppResult<Cut> {
    let (Some(start), Some(end)) = (note.start, note.end) else {
        return Err(AppError::bad_request("Only highlights can be exported as audio"));
    };
    if end - start > MAX_SECONDS {
        return Err(AppError::bad_request(format!("Highlights over {} minutes can't be exported as audio", MAX_SECONDS as i64 / 60)));
    }
    let episode_id = match note.episode_id {
        Some(id) if note.available => id,
        _ => return Err(AppError::not_found("The episode is no longer in your library")),
    };
    let _slot = tokio::time::timeout(QUEUE_TIMEOUT, SLOTS.acquire())
        .await
        .map_err(|_| AppError::too_many_requests("Other highlights are being exported. Try again in a moment."))?
        .map_err(|e| AppError::internal(e.to_string()))?;
    tokio::time::timeout(TIMEOUT, async {
        let source = source(db, user_id, episode_id, note.item == NoteItem::Video).await?;
        let title = note.title.as_ref().or(note.episode_title.as_ref()).map(String::as_str).unwrap_or_default();
        let audio = run_ffmpeg(source.path(), start, end - start, title, &note.podcast_name).await?;
        Ok(Cut { audio, from_server: matches!(source, Source::Server(_)) })
    })
    .await
    .map_err(|_| AppError::service_unavailable("Exporting the highlight took too long"))?
}

/// The episode's file on the server, if there is one.
pub async fn server_copy(db: &DatabasePool, user_id: i32, episode_id: i32, is_youtube: bool) -> AppResult<Option<PathBuf>> {
    let existing = |path: String| Some(PathBuf::from(path)).filter(|p| p.is_file());
    if is_youtube {
        return Ok(db
            .get_youtube_video_location(episode_id, user_id)
            .await?
            .and_then(existing));
    }
    // The user's own download, else anyone's: the episode is the same.
    if let Some(path) = db.get_download_location(episode_id, user_id).await?.and_then(existing) {
        return Ok(Some(path));
    }
    if let Some(path) = audio_processing::episode_downloads(db, episode_id).await.map_err(AppError::internal)?.into_iter().next() {
        return Ok(Some(PathBuf::from(path.path)));
    }
    Ok(None)
}

async fn source(db: &DatabasePool, user_id: i32, episode_id: i32, is_youtube: bool) -> AppResult<Source> {
    if let Some(path) = server_copy(db, user_id, episode_id, is_youtube).await? {
        return Ok(Source::Server(path));
    }
    if is_youtube {
        return Err(AppError::not_found("This video's audio isn't on the server"));
    }
    let url = db
        .get_episode_url_for_stream(episode_id, user_id)
        .await?
        .ok_or_else(|| AppError::not_found("Episode not found"))?;
    if let Some(local) = url.strip_prefix("local://") {
        return Ok(Source::Server(crate::handlers::local_podcast::validate_local_media_path(local)?));
    }
    fetch(db, user_id, episode_id, &url).await.map(Source::Fetched)
}

/// The feed address and login of the user's podcast an episode is in.
pub async fn feed_login(db: &DatabasePool, user_id: i32, episode_id: i32) -> AppResult<(String, Option<String>, Option<String>)> {
    let row: Option<(String, Option<String>, Option<String>)> = dialect_match!(db, {
        pg(pool) => {
            q::query_as(r#"SELECT p.feedurl, p.username, p.password FROM "Episodes" e JOIN "Podcasts" p ON p.feedid = e.feedid
                           WHERE e.episodeid = $1 AND p.userid = $2 ORDER BY p.podcastid LIMIT 1"#)
                .bind(episode_id)
                .bind(user_id)
                .fetch_optional(pool)
                .await?
        },
        mysql(pool) => {
            sqlx::query_as("SELECT p.FeedURL, p.Username, p.Password FROM Episodes e JOIN Podcasts p ON p.FeedID = e.FeedID
                            WHERE e.EpisodeID = ? AND p.UserID = ? ORDER BY p.PodcastID LIMIT 1")
                .bind(episode_id)
                .bind(user_id)
                .fetch_optional(pool)
                .await?
        },
    });
    row.ok_or_else(|| AppError::not_found("Episode not found"))
}

fn remove_stale(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let old = entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > STALE);
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Delete what an export left behind when the server stopped in the middle of it.
pub fn clean_up_leftovers() {
    remove_stale(Path::new(&crate::paths::highlight_tmp_dir()));
}

async fn fetch(db: &DatabasePool, user_id: i32, episode_id: i32, url: &str) -> AppResult<TempAudio> {
    let failed = |what: String| {
        warn!("Fetching episode {} to export a highlight failed: {}", episode_id, what);
        AppError::service_unavailable("The episode's audio couldn't be fetched")
    };
    url_guard::ensure_safe_public_url_async(url).await.map_err(failed)?;
    let (feed_url, username, password) = feed_login(db, user_id, episode_id).await?;
    let client = url_guard::guarded_client().user_agent(http::PINEPODS_USER_AGENT).build()?;
    let mut request = client.get(url).header("Accept", "*/*");
    if let Some((u, p)) = http::feed_credentials_for(url, &feed_url, username.as_deref(), password.as_deref()) {
        request = request.basic_auth(u, Some(p));
    }
    let mut response = request
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| failed(e.without_url().to_string()))?;
    if let Err(e) = crate::services::tasks::ensure_episode_file(&response) {
        warn!("Not exporting a highlight of episode {}: {}", episode_id, e);
        return Err(AppError::bad_request("This episode has no audio file to export from"));
    }
    let too_large = || AppError::bad_request("This episode is too large to export a highlight from. Download it to the server first.");
    if response.content_length().is_some_and(|n| n > MAX_REMOTE_BYTES) {
        return Err(too_large());
    }

    let dir = PathBuf::from(crate::paths::highlight_tmp_dir());
    tokio::fs::create_dir_all(&dir).await?;
    remove_stale(&dir);
    let temp = TempAudio(dir.join(uuid::Uuid::new_v4().to_string()));
    let mut file = tokio::fs::File::create(&temp.0).await?;
    let mut written = 0u64;
    while let Some(chunk) = response.chunk().await.map_err(|e| failed(e.without_url().to_string()))? {
        written += chunk.len() as u64;
        if written > MAX_REMOTE_BYTES {
            return Err(too_large());
        }
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    Ok(temp)
}

async fn run_ffmpeg(path: &Path, start: f64, seconds: f64, title: &str, show: &str) -> AppResult<Vec<u8>> {
    let mut command = ffmpeg();
    command
        .args(["-ss", &format!("{start:.3}"), "-t", &format!("{seconds:.3}"), "-i"])
        .arg(super::ffmpeg::input(path))
        .args(["-map", "0:a:0", "-map_metadata", "-1", "-map_chapters", "-1"])
        .args(["-metadata", &format!("title={title}"), "-metadata", &format!("artist={show}")])
        // A constant bit rate without the Xing header, which can't be filled in on a pipe.
        .args(["-c:a", "libmp3lame", "-b:a", "128k", "-ar", "44100", "-ac", "2", "-write_xing", "0", "-f", "mp3", "pipe:1"]);
    let audio = output_of(command).await?;
    if audio.len() < 1024 {
        return Err(AppError::bad_request("The highlight is past the end of the episode's audio"));
    }
    Ok(audio)
}

/// An MP3 cut earlier with another title in its tags.
pub async fn retitled(path: &Path, title: &str, show: &str) -> AppResult<Vec<u8>> {
    let mut command = ffmpeg();
    command
        .arg("-i")
        .arg(super::ffmpeg::input(path))
        .args(["-map", "0:a:0", "-map_metadata", "-1", "-c", "copy"])
        .args(["-metadata", &format!("title={title}"), "-metadata", &format!("artist={show}")])
        .args(["-write_xing", "0", "-f", "mp3", "pipe:1"]);
    output_of(command).await
}

fn ffmpeg() -> tokio::process::Command {
    let mut command = tokio::process::Command::new("ffmpeg");
    command.args(["-hide_banner", "-nostats", "-nostdin", "-loglevel", "error"]).args(super::ffmpeg::EPISODE_FILE);
    command
}

async fn output_of(mut command: tokio::process::Command) -> AppResult<Vec<u8>> {
    let mut child = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| AppError::internal(format!("Could not start ffmpeg: {e}")))?;
    let (Some(mut stdout), Some(mut stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(AppError::internal("ffmpeg has no output"));
    };
    let mut audio = Vec::new();
    let mut errors = Vec::new();
    let (read, drained) = tokio::join!(stdout.read_to_end(&mut audio), stderr.read_to_end(&mut errors));
    read?;
    drained?;
    let status = child.wait().await?;
    if !status.success() {
        warn!("ffmpeg could not cut a highlight ({}): {}", status, String::from_utf8_lossy(&errors).lines().last().unwrap_or(""));
        return Err(AppError::internal("The highlight couldn't be cut from the episode's audio"));
    }
    Ok(audio)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("pinepods-highlight-{}-{name}", uuid::Uuid::new_v4()))
    }

    #[tokio::test]
    async fn playlists_are_not_followed() {
        let sound = TempAudio(temp("sound.mp3"));
        let made = std::process::Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=duration=2"])
            .arg(&sound.0)
            .status()
            .unwrap();
        assert!(made.success());
        assert!(run_ffmpeg(&sound.0, 0.0, 1.0, "", "").await.is_ok());
        let name = sound.0.file_name().unwrap().to_str().unwrap();
        let lists = [
            format!("#EXTM3U\n#EXT-X-TARGETDURATION:10\n#EXTINF:10,\n{}\n#EXT-X-ENDLIST\n", sound.0.display()),
            // A plain name: ffmpeg itself turns down whole paths here.
            format!("ffconcat version 1.0\nfile {name}\n"),
        ];
        for text in lists {
            let list = TempAudio(temp("episode.mp3"));
            std::fs::write(&list.0, &text).unwrap();
            assert!(run_ffmpeg(&list.0, 0.0, 1.0, "", "").await.is_err(), "{text}");
        }
    }

    #[test]
    fn temp_files_go_when_dropped() {
        let path = temp("gone");
        std::fs::write(&path, b"x").unwrap();
        drop(TempAudio(path.clone()));
        assert!(!path.exists());
    }
}
