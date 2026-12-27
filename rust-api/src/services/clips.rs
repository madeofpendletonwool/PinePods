//! Clips: highlights with a title. Their audio, covers and videos are made when asked for and kept
//! as a cache with an age and size limit. Strangers reach a clip through its public link, so
//! what they can set off is limited separately from what its owner can.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;
use tracing::{info, warn};

use crate::database::listening_notes::{ListeningNote, NoteItem};
use crate::database::DatabasePool;
use crate::error::{AppError, AppResult};
use crate::services::clip_video::{self, Shape};
use crate::services::rate_limit::RateLimiter;
use crate::services::{highlight_audio, note_text, transcription_openai};
use crate::AppState;

pub const MAX_SECONDS: f64 = highlight_audio::MAX_SECONDS;
pub const MIN_SECONDS: f64 = 1.0;
/// Longest clip a video is made of.
pub const MAX_VIDEO_SECONDS: f64 = 180.0;
/// Live links one user can have.
pub const MAX_LINKS: i64 = 200;

/// Everything kept together takes at most this much.
const MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const KEEP: Duration = Duration::from_secs(7 * 24 * 3600);
/// Files younger than this are left alone: they may still be in the making.
const GRACE: Duration = Duration::from_secs(3600);
const VIDEO_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// Videos being made and waiting to be, for everybody together.
const MAX_JOBS: usize = 10;
/// After a public visit couldn't get a clip's audio, the next ones don't try for this long.
const RETRY_AFTER: Duration = Duration::from_secs(10 * 60);
/// Bars in the waveform.
const PEAKS: usize = 64;

static OWNER_CUTS: RateLimiter<i32> = RateLimiter::new(120, Duration::from_secs(3600));
static OWNER_VIDEOS: RateLimiter<i32> = RateLimiter::new(30, Duration::from_secs(3600));
/// Clips strangers are waiting for, and those being cut for them.
static PUBLIC_WAITING: Semaphore = Semaphore::const_new(20);
static PUBLIC_CUTS: Semaphore = Semaphore::const_new(1);
static VIDEO_SLOT: Semaphore = Semaphore::const_new(1);

static MAKING: LazyLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> = LazyLock::new(Default::default);
static FAILED: LazyLock<Mutex<HashMap<PathBuf, Instant>>> = LazyLock::new(Default::default);
static JOBS: LazyLock<Mutex<HashMap<PathBuf, Job>>> = LazyLock::new(Default::default);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Asker {
    Owner,
    Public,
}

fn dir() -> PathBuf {
    PathBuf::from(crate::paths::clips_dir())
}

fn fingerprint(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part.as_bytes());
    }
    hex::encode(hash.finalize())[..16].to_string()
}

/// What all files of a clip start with: its id, and its client id since databases get restored.
fn prefix(clip: &ListeningNote) -> String {
    format!("{}-{}-", clip.note_id, fingerprint(&[&clip.client_id]))
}

/// The id a file is named after.
fn note_id_of(name: &str) -> Option<i32> {
    name.split('-').next()?.parse().ok()
}

fn audio_path(clip: &ListeningNote, from_server: bool) -> PathBuf {
    let times = format!("{:.3}-{:.3}", clip.start.unwrap_or(0.0), clip.end.unwrap_or(0.0));
    let source = if from_server { "server" } else { "feed" };
    dir().join(format!("{}{}-{source}.mp3", prefix(clip), fingerprint(&[&times])))
}

async fn exists(path: &Path) -> bool {
    tokio::fs::try_exists(path).await.unwrap_or(false)
}

/// Write a file so that it's there completely or not at all.
async fn put(path: &Path, bytes: &[u8]) -> AppResult<()> {
    tokio::fs::create_dir_all(dir()).await?;
    let part = path.with_extension(format!("{}.part", uuid::Uuid::new_v4().simple()));
    let written = async {
        tokio::fs::write(&part, bytes).await?;
        tokio::fs::rename(&part, path).await
    }
    .await;
    if written.is_err() {
        let _ = tokio::fs::remove_file(&part).await;
    }
    Ok(written?)
}

async fn is_on_server(db: &DatabasePool, user_id: i32, clip: &ListeningNote) -> bool {
    match clip.episode_id {
        Some(id) if clip.available => {
            highlight_audio::server_copy(db, user_id, id, clip.item == NoteItem::Video).await.is_ok_and(|p| p.is_some())
        }
        _ => false,
    }
}

/// The clip's audio if it's ready.
pub async fn ready_audio(clip: &ListeningNote) -> Option<PathBuf> {
    for from_server in [true, false] {
        let path = audio_path(clip, from_server);
        if exists(&path).await {
            return Some(path);
        }
    }
    None
}

/// The clip's audio, cut now if it isn't there yet.
pub async fn audio(db: &DatabasePool, user_id: i32, clip: &ListeningNote, asker: Asker) -> AppResult<PathBuf> {
    let ready = ready_audio(clip).await;
    if let Some(path) = &ready {
        // A cut from the feed can be off by an ad, so its owner gets a better one once the
        // server has the episode. Visitors keep hearing what was shared.
        if *path == audio_path(clip, true) || asker == Asker::Public || !is_on_server(db, user_id, clip).await {
            return Ok(path.clone());
        }
    }
    let key = audio_path(clip, true);
    let _waiting = match asker {
        Asker::Public => {
            let failed = lock(&FAILED).get(&key).is_some_and(|t| t.elapsed() < RETRY_AFTER);
            let waiting = PUBLIC_WAITING.try_acquire();
            if failed || waiting.is_err() {
                return Err(AppError::service_unavailable("This clip's audio isn't available right now"));
            }
            waiting.ok()
        }
        Asker::Owner if !OWNER_CUTS.allow(user_id) => {
            return Err(AppError::too_many_requests("You've made many clips in the last hour. Try again later."));
        }
        Asker::Owner => None,
    };
    let (db, clip) = (db.clone(), clip.clone());
    // On its own task: a player that gives up waiting and asks again finds the work under way.
    let made = tokio::spawn(async move {
        let making = lock(&MAKING).entry(key.clone()).or_default().clone();
        let _making = making.lock().await;
        let result = async {
            if exists(&key).await {
                return Ok(key.clone());
            }
            let _slot = match asker {
                Asker::Public => {
                    // Somebody else's wait may have ended with the audio.
                    if let Some(path) = ready_audio(&clip).await {
                        return Ok(path);
                    }
                    PUBLIC_CUTS.acquire().await.ok()
                }
                Asker::Owner => None,
            };
            cut(&db, user_id, &clip).await
        }
        .await;
        lock(&MAKING).remove(&key);
        let mut failed = lock(&FAILED);
        failed.retain(|_, t| t.elapsed() < RETRY_AFTER);
        match &result {
            Ok(_) => failed.remove(&key),
            // Only the server was busy: the next one can try.
            Err(AppError::TooManyRequests(_)) => None,
            Err(_) => failed.insert(key, Instant::now()),
        };
        result
    })
    .await
    .map_err(|e| AppError::internal(format!("Cutting the clip failed: {e}")))?;
    match (made, ready) {
        (Err(e), Some(path)) => {
            warn!("Cutting a clip again from the server's download failed: {}", e);
            Ok(path)
        }
        (made, _) => made,
    }
}

async fn cut(db: &DatabasePool, user_id: i32, clip: &ListeningNote) -> AppResult<PathBuf> {
    let made = highlight_audio::cut(db, user_id, clip).await?;
    let path = audio_path(clip, made.from_server);
    put(&path, &made.audio).await?;
    if made.from_server {
        remove(&audio_path(clip, false)).await;
    }
    match peaks_of(&path).await {
        Ok(peaks) => put(&path.with_extension("peaks"), &peaks).await?,
        Err(e) => warn!("Reading the waveform of a clip failed: {}", e),
    }
    // Deleted or changed while it was being cut.
    match db.get_note(user_id, clip.note_id).await? {
        Some(now) if (now.start, now.end) == (clip.start, clip.end) && now.title.is_some() => {
            if now.title != clip.title {
                retitle(&path, &now).await;
            }
        }
        _ => {
            remove(&path).await;
            return Err(AppError::not_found("The clip was changed or deleted"));
        }
    }
    keep_within_limit().await;
    Ok(path)
}

/// Put a clip's title in audio cut before it was renamed. Visitors shouldn't find the old one there.
async fn retitle(audio: &Path, clip: &ListeningNote) {
    let made = highlight_audio::retitled(audio, clip.title.as_deref().unwrap_or_default(), &clip.podcast_name).await;
    let kept = match made {
        Ok(bytes) => put(audio, &bytes).await,
        Err(e) => Err(e),
    };
    if let Err(e) = kept {
        warn!("Renaming the audio of clip {} failed: {}", clip.note_id, e);
        remove(audio).await;
    }
}

/// After only a clip's title changed: its audio gets the new one, and a video with the old one
/// isn't finished.
pub async fn renamed(clip: &ListeningNote) {
    stop_videos(clip);
    for from_server in [true, false] {
        let path = audio_path(clip, from_server);
        if exists(&path).await {
            retitle(&path, clip).await;
        }
    }
}

async fn remove(audio: &Path) {
    let _ = tokio::fs::remove_file(audio).await;
    let _ = tokio::fs::remove_file(audio.with_extension("peaks")).await;
}

/// How loud each part of the audio is, 0 to 100.
async fn peaks_of(audio: &Path) -> Result<Vec<u8>, String> {
    let pcm = transcription_openai::audio::decode_pcm(&audio.to_string_lossy()).await?;
    Ok(loudness(&pcm, PEAKS))
}

fn loudness(pcm: &[i16], bars: usize) -> Vec<u8> {
    if pcm.is_empty() {
        return Vec::new();
    }
    let levels: Vec<f64> = (0..bars)
        .map(|i| {
            let part = &pcm[i * pcm.len() / bars..((i + 1) * pcm.len() / bars).max(i * pcm.len() / bars + 1).min(pcm.len())];
            (part.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / part.len().max(1) as f64).sqrt()
        })
        .collect();
    let max = levels.iter().copied().fold(1.0, f64::max);
    levels.iter().map(|l| ((l / max).sqrt() * 100.0).round() as u8).collect()
}

/// The waveform of audio [`audio`] returned; empty when it isn't known.
pub async fn peaks(audio: &Path) -> Vec<u8> {
    tokio::fs::read(audio.with_extension("peaks")).await.unwrap_or_default().into_iter().take(PEAKS).map(|p| p.min(100)).collect()
}

/// A square JPEG of the clip's artwork. None when there isn't any that can be read.
pub async fn cover(state: &AppState, clip: &ListeningNote) -> Option<PathBuf> {
    let artwork = clip.artwork.as_deref().filter(|a| !a.is_empty())?;
    let path = dir().join(format!("{}{}-cover.jpg", prefix(clip), fingerprint(&[artwork])));
    if exists(&path).await {
        return Some(path);
    }
    let recently = |failed: &HashMap<PathBuf, Instant>| failed.get(&path).is_some_and(|t| t.elapsed() < RETRY_AFTER);
    if recently(&lock(&FAILED)) {
        return None;
    }
    let bytes = match artwork.strip_prefix("/api/local-media/_artwork/") {
        Some(name) if !name.contains(['/', '\\']) && !name.starts_with('.') => {
            tokio::fs::read(Path::new(&crate::paths::local_media_dir()).join("_artwork").join(name)).await.ok()
        }
        Some(_) => None,
        None => crate::handlers::proxy::original_image(state, artwork).await.ok().map(|(_, bytes)| bytes.to_vec()),
    };
    let made = match bytes {
        Some(bytes) => {
            let permit = crate::handlers::proxy::THUMB_DECODES.acquire().await.ok()?;
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                clip_video::square_cover(&bytes)
            })
            .await
            .ok()
            .flatten()
        }
        None => None,
    };
    match made {
        Some(jpeg) if put(&path, &jpeg).await.is_ok() => Some(path),
        _ => {
            lock(&FAILED).insert(path, Instant::now());
            None
        }
    }
}

/// Which words a video shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Captions {
    /// From the podcast's own or the server's transcript, if there is one with times.
    #[default]
    Transcript,
    /// From the transcript the user uploaded. Never chosen unasked: it's private to them.
    Uploaded,
    None,
}

/// Fetch the feed's transcript of an episode if that hasn't happened yet, waiting no longer than
/// `patience`. A clip does without when it can't be had.
pub async fn have_transcript(db: &DatabasePool, episode_id: i32, patience: Duration) {
    match tokio::time::timeout(patience, crate::services::feed_transcripts::store_now(db, episode_id)).await {
        Ok(Err(e)) => tracing::warn!("Could not store the transcript of episode {}: {}", episode_id, e),
        Err(_) => tracing::debug!("The transcript of episode {} is taking too long", episode_id),
        Ok(Ok(())) => {}
    }
}

/// The transcript's lines during a clip, for captions.
pub async fn caption_lines(db: &DatabasePool, user_id: i32, clip: &ListeningNote, captions: Captions) -> AppResult<Vec<note_text::Line>> {
    let (Some(id), Some(start), Some(end), true) = (clip.episode_id, clip.start, clip.end, clip.available) else { return Ok(Vec::new()) };
    let is_video = clip.item == NoteItem::Video;
    let segments = match captions {
        Captions::Transcript => db.transcript_segments(None, id, is_video).await?,
        Captions::Uploaded => db.uploaded_segments(user_id, id, is_video).await?,
        Captions::None => None,
    };
    Ok(segments.map(|s| note_text::within(&note_text::lines(&s), start, end)).unwrap_or_default())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum VideoState {
    Ready,
    Rendering,
    Failed,
}

#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct VideoStatus {
    pub status: VideoState,
    /// Percent done.
    pub progress: u8,
}

struct Job {
    user_id: i32,
    note_id: i32,
    progress: Arc<AtomicU8>,
    /// None once it failed; the next question gets told, and the one after starts over.
    task: Option<tokio::task::AbortHandle>,
}

struct Wanted {
    path: PathBuf,
    lines: Vec<note_text::Line>,
}

async fn wanted(db: &DatabasePool, user_id: i32, clip: &ListeningNote, shape: Shape, captions: Captions) -> AppResult<Wanted> {
    let (Some(start), Some(end)) = (clip.start, clip.end) else { return Err(AppError::bad_request("Only clips can become a video")) };
    if end - start > MAX_VIDEO_SECONDS {
        return Err(AppError::bad_request(format!("Videos can be made of clips up to {} minutes", MAX_VIDEO_SECONDS as i64 / 60)));
    }
    let lines = caption_lines(db, user_id, clip, captions).await?;
    let words = lines.iter().map(|l| format!("{:.2} {}", l.start, l.text)).collect::<Vec<_>>().join("\n");
    let key = fingerprint(&[
        clip_video::VERSION,
        clip.title.as_deref().unwrap_or_default(),
        clip.episode_title.as_deref().unwrap_or_default(),
        &clip.podcast_name,
        clip.artwork.as_deref().unwrap_or_default(),
        &format!("{start:.3}-{end:.3}"),
        &words,
    ]);
    Ok(Wanted { path: dir().join(format!("{}{key}-{}.mp4", prefix(clip), shape.name())), lines })
}

/// The finished video, if there is one.
pub async fn ready_video(db: &DatabasePool, user_id: i32, clip: &ListeningNote, shape: Shape, captions: Captions) -> AppResult<Option<PathBuf>> {
    let path = wanted(db, user_id, clip, shape, captions).await?.path;
    Ok(exists(&path).await.then_some(path))
}

/// Start making a video, or say how far it is.
pub async fn video(state: &AppState, user_id: i32, clip: &ListeningNote, shape: Shape, captions: Captions) -> AppResult<VideoStatus> {
    let Wanted { path, lines } = wanted(&state.db_pool, user_id, clip, shape, captions).await?;
    if exists(&path).await {
        return Ok(VideoStatus { status: VideoState::Ready, progress: 100 });
    }
    let mut jobs = lock(&JOBS);
    if let Some(job) = jobs.get(&path) {
        let progress = job.progress.load(Ordering::Relaxed);
        if job.task.is_some() {
            return Ok(VideoStatus { status: VideoState::Rendering, progress });
        }
        jobs.remove(&path);
        return Ok(VideoStatus { status: VideoState::Failed, progress });
    }
    let running = || jobs.values().filter(|j| j.task.is_some());
    if running().any(|j| j.user_id == user_id) {
        return Err(AppError::too_many_requests("Another video of yours is still being made"));
    }
    if running().count() >= MAX_JOBS {
        return Err(AppError::too_many_requests("The server is busy making videos. Try again in a few minutes."));
    }
    if !OWNER_VIDEOS.allow(user_id) {
        return Err(AppError::too_many_requests("You've made many videos in the last hour. Try again later."));
    }
    let progress = Arc::new(AtomicU8::new(0));
    let (state, clip, target, done) = (state.clone(), clip.clone(), path.clone(), progress.clone());
    let note_id = clip.note_id;
    let task = tokio::spawn(async move {
        let started = Instant::now();
        let result = async {
            // Waiting for others' videos doesn't count.
            let _slot = VIDEO_SLOT.acquire().await.map_err(|e| e.to_string())?;
            match tokio::time::timeout(VIDEO_TIMEOUT, render(&state, user_id, &clip, shape, lines, &target, &done)).await {
                Ok(result) => result.map_err(|e| e.to_string()),
                Err(_) => Err("it took too long".to_string()),
            }
        }
        .await;
        {
            let mut jobs = lock(&JOBS);
            match &result {
                Ok(()) => {
                    jobs.remove(&target);
                }
                Err(_) => {
                    if let Some(job) = jobs.get_mut(&target) {
                        job.task = None;
                    }
                }
            }
        }
        match result {
            Ok(()) => info!("Made a video of clip {} in {:.0}s", clip.note_id, started.elapsed().as_secs_f64()),
            Err(e) => warn!("Making a video of clip {} failed: {}", clip.note_id, e),
        }
        keep_within_limit().await;
    });
    // Failures nobody asked about again.
    if jobs.len() > 100 {
        jobs.retain(|_, j| j.task.is_some());
    }
    jobs.insert(path, Job { user_id, note_id, progress, task: Some(task.abort_handle()) });
    Ok(VideoStatus { status: VideoState::Rendering, progress: 0 })
}

/// A folder deleted with everything in it when dropped, also when the work is cancelled.
struct WorkDir(PathBuf);

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn render(
    state: &AppState,
    user_id: i32,
    clip: &ListeningNote,
    shape: Shape,
    lines: Vec<note_text::Line>,
    target: &Path,
    progress: &AtomicU8,
) -> AppResult<()> {
    let audio = audio(&state.db_pool, user_id, clip, Asker::Owner).await?;
    let work = WorkDir(dir().join(format!("work-{}", uuid::Uuid::new_v4().simple())));
    tokio::fs::create_dir_all(&work.0).await?;
    let video = clip_video::Video {
        title: clip.title.clone().unwrap_or_default(),
        podcast: clip.podcast_name.clone(),
        shape,
        seconds: clip.end.unwrap_or(0.0) - clip.start.unwrap_or(0.0),
        cover: cover(state, clip).await,
        peaks: peaks(&audio).await,
        lines,
    };
    let made = clip_video::render(video, &audio, &work.0, progress).await.map_err(AppError::internal)?;
    tokio::fs::rename(&made, target).await?;
    Ok(())
}

fn stop_videos(clip: &ListeningNote) {
    let prefix = prefix(clip);
    lock(&JOBS).retain(|path, job| {
        let ours = job.note_id == clip.note_id && path.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&prefix));
        if let (true, Some(task)) = (ours, &job.task) {
            task.abort();
        }
        !ours
    });
}

/// Delete everything made from a clip and stop what is being made, after it was deleted, cut
/// anew or turned back into a highlight.
pub async fn forget(clip: &ListeningNote) {
    stop_videos(clip);
    let prefix = prefix(clip);
    for file in files().await.into_iter().filter(|f| f.name.starts_with(&prefix)) {
        file.remove().await;
    }
}

struct Kept {
    name: String,
    path: PathBuf,
    bytes: u64,
    age: Duration,
    is_dir: bool,
}

impl Kept {
    async fn remove(&self) {
        let removed = if self.is_dir { tokio::fs::remove_dir_all(&self.path).await } else { tokio::fs::remove_file(&self.path).await };
        if let Err(e) = removed {
            if e.kind() != std::io::ErrorKind::NotFound {
                warn!("Could not remove {}: {}", self.path.display(), e);
            }
        }
    }
}

async fn files() -> Vec<Kept> {
    let mut found = Vec::new();
    let Ok(mut entries) = tokio::fs::read_dir(dir()).await else { return found };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let Ok(meta) = entry.metadata().await else { continue };
        found.push(Kept {
            name: entry.file_name().to_string_lossy().into_owned(),
            path: entry.path(),
            bytes: meta.len(),
            age: meta.modified().ok().and_then(|t| SystemTime::now().duration_since(t).ok()).unwrap_or_default(),
            is_dir: meta.is_dir(),
        });
    }
    found
}

/// The files that have to go for the rest to fit `limit`: videos before audio, which links
/// need, and the oldest first.
fn over_limit(mut files: Vec<Kept>, limit: u64) -> Vec<Kept> {
    let mut total: u64 = files.iter().map(|f| f.bytes).sum();
    files.sort_by_key(|f| (!f.name.ends_with(".mp4"), std::cmp::Reverse(f.age)));
    files
        .into_iter()
        .take_while(|f| {
            let over = total > limit;
            total -= f.bytes;
            over
        })
        .collect()
}

async fn keep_within_limit() {
    let files = files().await.into_iter().filter(|f| !f.is_dir && !f.name.ends_with(".part")).collect();
    for file in over_limit(files, MAX_BYTES) {
        file.remove().await;
    }
}

/// Delete what isn't needed any more: files of clips that are gone, those older than a week
/// except the audio and cover of a live link, and leftovers of interrupted work.
pub async fn clean_up(db: &DatabasePool) {
    let old: Vec<Kept> = files().await.into_iter().filter(|f| f.age > GRACE).collect();
    let mut ids: Vec<i32> = old.iter().filter_map(|f| note_id_of(&f.name)).collect();
    ids.sort_unstable();
    ids.dedup();
    let clips = match db.clips_among(&ids).await {
        Ok(clips) => clips,
        Err(e) => return warn!("Cleaning up clips failed: {}", e),
    };
    for file in old {
        let live = note_id_of(&file.name).and_then(|id| clips.get(&id).copied());
        let keep = !file.is_dir
            && !file.name.ends_with(".part")
            && live.is_some_and(|live| file.age < KEEP || (live && !file.name.ends_with(".mp4")));
        if !keep {
            file.remove().await;
        }
    }
    keep_within_limit().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn videos_and_old_files_make_room_first() {
        let file = |name: &str, bytes, age| Kept { name: name.into(), path: name.into(), bytes, age: Duration::from_secs(age), is_dir: false };
        let all = || vec![file("1-a.mp3", 10, 900), file("1-b.mp4", 10, 5), file("1-c.mp4", 10, 50), file("1-d.mp3", 10, 1)];
        let gone = |limit| over_limit(all(), limit).into_iter().map(|f| f.name).collect::<Vec<_>>();
        assert!(gone(40).is_empty());
        assert_eq!(gone(39), ["1-c.mp4"]);
        assert_eq!(gone(15), ["1-c.mp4", "1-b.mp4", "1-a.mp3"]);
    }

    #[test]
    fn loudness_is_relative() {
        let pcm: Vec<i16> = (0..1000).map(|i| if i < 500 { 0 } else { 8000 }).collect();
        assert_eq!(loudness(&pcm, 4), [0, 0, 100, 100]);
        assert_eq!(loudness(&[5, 5], 4).len(), 4);
        assert!(loudness(&[], 4).is_empty());
    }
}
