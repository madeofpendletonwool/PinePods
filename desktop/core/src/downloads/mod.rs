//! Episodes downloaded to this computer, for listening offline.
//!
//! Not the server's downloads (those are files on the server, managed through the
//! API). Each account gets its own folder under [`paths::downloads_dir`]: episode ids
//! are only unique on one server. A few downloads run at a time; an interrupted one
//! continues from where it stopped, and unfinished ones carry on at the next start.

pub mod auto;
pub mod fetch;
pub mod index;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tokio::sync::{Semaphore, watch};
use tokio::task::AbortHandle;

use crate::api::{Episode, EpisodeKey};
use crate::art::{self, Artwork};
use crate::paths;
use crate::playback::LocalAudio;

use index::{ART_DIR, PART_SUFFIX};
pub use index::{DownloadEntry, Index, QueueMemory};

/// Downloads running at once; the rest wait their turn.
pub const MAX_CONCURRENT: usize = 2;

/// Waits before each retry of a download that failed on the network.
const RETRY_DELAYS: [Duration; 3] = [
    Duration::from_secs(2),
    Duration::from_secs(10),
    Duration::from_secs(30),
];

/// How often progress is published while bytes arrive.
const PROGRESS_EVERY: Duration = Duration::from_millis(250);

/// Saved positions are written to disk at most this often while playing.
const POSITION_SAVE_EVERY: Duration = Duration::from_secs(60);

/// Where to fetch an episode's audio from.
pub type UrlFor = Arc<dyn Fn(&Episode) -> String + Send + Sync>;

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Queued,
    Downloading { received: u64, total: Option<u64> },
    Failed(String),
}

impl Status {
    /// 0–1 when the size is known.
    pub fn fraction(&self) -> Option<f32> {
        match self {
            Status::Downloading {
                received,
                total: Some(total),
            } if *total > 0 => Some((*received as f32 / *total as f32).clamp(0.0, 1.0)),
            _ => None,
        }
    }
}

/// A download that isn't finished.
#[derive(Debug, Clone)]
pub struct Active {
    pub episode: Episode,
    pub status: Status,
}

/// Everything there is to show, published whenever it changes.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    /// Finished downloads, newest first.
    pub done: Arc<Vec<DownloadEntry>>,
    /// In the order they were asked for.
    pub active: Vec<Active>,
    pub total_bytes: u64,
    /// The account's folder, for resolving [`DownloadEntry::file`].
    pub dir: PathBuf,
}

impl Snapshot {
    pub fn entry(&self, key: EpisodeKey) -> Option<&DownloadEntry> {
        self.done.iter().find(|e| e.key() == key)
    }

    pub fn active(&self, key: EpisodeKey) -> Option<&Active> {
        self.active.iter().find(|a| a.episode.key() == key)
    }

    /// The saved cover of a download, if there is one.
    pub fn artwork_path(&self, entry: &DownloadEntry) -> Option<PathBuf> {
        let name = entry.artwork.as_ref()?;
        Some(self.dir.join(ART_DIR).join(name))
    }
}

/// The account's downloads folder: `<downloads>/<server>-<user>`.
pub fn account_dir(server: &str, user_id: i64) -> std::io::Result<PathBuf> {
    Ok(paths::downloads_dir()?.join(account_folder_name(server, user_id)))
}

fn account_folder_name(server: &str, user_id: i64) -> String {
    let server = crate::api::http::normalize_server_url(server);
    let host = server
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    let host: String = host
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("{host}-{user_id}")
}

/// The download manager. Cheap to clone.
#[derive(Clone)]
pub struct Downloads {
    inner: Arc<Inner>,
}

struct Inner {
    dir: PathBuf,
    http: crate::net::Client,
    url_for: UrlFor,
    artwork: Option<Artwork>,
    permits: Arc<Semaphore>,
    state: Mutex<State>,
    snapshot: watch::Sender<Snapshot>,
}

struct State {
    index: Index,
    jobs: Vec<Job>,
    next_job: u64,
    delete_after_playing: bool,
    /// The finished list as last published, so progress updates don't copy it.
    done: Arc<Vec<DownloadEntry>>,
    last_position_save: Option<Instant>,
    positions_dirty: bool,
}

struct Job {
    id: u64,
    episode: Episode,
    status: Status,
    task: Option<AbortHandle>,
}

impl Downloads {
    /// Opens the downloads in `dir` and carries on with unfinished ones. Must be called
    /// inside a Tokio runtime. `http` should have no overall timeout, like
    /// [`build_media_client`](crate::api::http::build_media_client).
    pub fn start(
        dir: PathBuf,
        http: crate::net::Client,
        url_for: UrlFor,
        artwork: Option<Artwork>,
    ) -> std::io::Result<Self> {
        std::fs::create_dir_all(dir.join(ART_DIR))?;
        let mut index = Index::load(&dir);
        if index.prune_missing(&dir) {
            tracing::info!("some downloaded episodes were deleted outside the app");
            if let Err(e) = index.save(&dir) {
                tracing::warn!("couldn't save the downloads index: {e}");
            }
        }
        let pending = index.pending.clone();
        let done = Arc::new(index.done.clone());
        let snapshot = Snapshot {
            done: done.clone(),
            active: Vec::new(),
            total_bytes: index.total_bytes(),
            dir: dir.clone(),
        };
        let downloads = Self {
            inner: Arc::new(Inner {
                dir,
                http,
                url_for,
                artwork,
                permits: Arc::new(Semaphore::new(MAX_CONCURRENT)),
                state: Mutex::new(State {
                    index,
                    jobs: Vec::new(),
                    next_job: 0,
                    delete_after_playing: false,
                    done,
                    last_position_save: None,
                    positions_dirty: false,
                }),
                snapshot: watch::channel(snapshot).0,
            }),
        };
        if !pending.is_empty() {
            tracing::info!(count = pending.len(), "resuming unfinished downloads");
            let mut state = downloads.inner.lock();
            for episode in pending {
                downloads.inner.spawn_job(&mut state, episode);
            }
            downloads.inner.publish(&mut state, false);
        }
        Ok(downloads)
    }

    pub fn dir(&self) -> &Path {
        &self.inner.dir
    }

    pub fn subscribe(&self) -> watch::Receiver<Snapshot> {
        self.inner.snapshot.subscribe()
    }

    pub fn snapshot(&self) -> Snapshot {
        self.inner.snapshot.borrow().clone()
    }

    /// Starts downloading `episode`, unless it's downloaded or on its way already.
    /// A failed download starts over (keeping what it had fetched).
    pub fn download(&self, episode: Episode) {
        let key = episode.key();
        let mut state = self.inner.lock();
        if state.index.get(key).is_some() {
            return;
        }
        if state
            .jobs
            .iter()
            .any(|j| j.episode.key() == key && !matches!(j.status, Status::Failed(_)))
        {
            return;
        }
        state.jobs.retain(|j| j.episode.key() != key);
        state.index.add_pending(episode.clone());
        tracing::debug!(episode_id = key.episode_id, "download queued");
        self.inner.spawn_job(&mut state, episode);
        self.inner.publish(&mut state, true);
    }

    /// Tries a failed download again.
    pub fn retry(&self, key: EpisodeKey) {
        let episode = {
            let state = self.inner.lock();
            state
                .jobs
                .iter()
                .find(|j| j.episode.key() == key && matches!(j.status, Status::Failed(_)))
                .map(|j| j.episode.clone())
        };
        if let Some(episode) = episode {
            self.download(episode);
        }
    }

    /// Stops a download that isn't finished and throws away what it fetched.
    pub fn cancel(&self, key: EpisodeKey) {
        let mut state = self.inner.lock();
        if self.inner.cancel_locked(&mut state, key) {
            self.inner.publish(&mut state, true);
        }
    }

    /// Deletes a downloaded episode (or cancels it, if it's still coming).
    pub fn delete(&self, key: EpisodeKey) {
        let mut state = self.inner.lock();
        let cancelled = self.inner.cancel_locked(&mut state, key);
        let removed = self.inner.delete_locked(&mut state, key);
        if cancelled || removed {
            self.inner.publish(&mut state, true);
        }
    }

    /// Cancels everything in progress and deletes every download of this account.
    pub fn delete_all(&self) {
        let mut state = self.inner.lock();
        let keys: Vec<_> = state.jobs.iter().map(|j| j.episode.key()).collect();
        for key in keys {
            self.inner.cancel_locked(&mut state, key);
        }
        let entries = std::mem::take(&mut state.index.done);
        for entry in &entries {
            remove_file(&self.inner.dir.join(&entry.file));
        }
        // Covers and any stray partial files too.
        if let Ok(files) = std::fs::read_dir(self.inner.dir.join(ART_DIR)) {
            for file in files.flatten() {
                remove_file(&file.path());
            }
        }
        if let Ok(files) = std::fs::read_dir(&self.inner.dir) {
            for file in files.flatten() {
                if file.file_name().to_string_lossy().ends_with(PART_SUFFIX) {
                    remove_file(&file.path());
                }
            }
        }
        tracing::info!(count = entries.len(), "deleted all downloads");
        self.inner.publish(&mut state, true);
    }

    /// The downloaded file for an episode, if it's here.
    pub fn local_file(&self, key: EpisodeKey) -> Option<PathBuf> {
        let state = self.inner.lock();
        let entry = state.index.get(key)?;
        let path = self.inner.dir.join(&entry.file);
        path.is_file().then_some(path)
    }

    pub fn set_delete_after_playing(&self, on: bool) {
        self.inner.lock().delete_after_playing = on;
    }

    /// Stops fetching. What's unfinished carries on at the next start.
    pub fn stop(&self) {
        for job in &self.inner.lock().jobs {
            if let Some(task) = &job.task {
                task.abort();
            }
        }
    }

    /// Writes positions not yet on disk. Call before quitting.
    pub fn flush(&self) {
        let mut state = self.inner.lock();
        if state.positions_dirty {
            self.inner.save(&mut state);
        }
    }
}

impl LocalAudio for Downloads {
    fn local_file(&self, episode: EpisodeKey) -> Option<PathBuf> {
        Downloads::local_file(self, episode)
    }

    fn unplayed(&self, episode: EpisodeKey) -> Option<Episode> {
        Downloads::local_file(self, episode)?;
        let state = self.inner.lock();
        let entry = state.index.done.iter().find(|e| e.key() == episode)?;
        (!entry.episode.completed).then(|| entry.episode.clone())
    }

    fn queue_seen(&self, queue: QueueMemory) {
        let mut state = self.inner.lock();
        if state.index.queue.as_ref() != Some(&queue) {
            state.index.queue = Some(queue);
            self.inner.publish(&mut state, true);
        }
    }

    fn last_queue(&self) -> Option<QueueMemory> {
        self.inner.lock().index.queue.clone()
    }

    /// Keeps the position with the download, so it resumes right without the server.
    fn position_saved(&self, episode: EpisodeKey, seconds: f64) {
        let mut state = self.inner.lock();
        let Some(entry) = state.index.get_mut(episode) else {
            return;
        };
        entry.episode.listen_duration = Some(seconds.max(0.0) as i64);
        entry.episode.completed = false;
        state.positions_dirty = true;
        let due = state
            .last_position_save
            .is_none_or(|at| at.elapsed() >= POSITION_SAVE_EVERY);
        if due {
            self.inner.publish(&mut state, true);
        }
    }

    fn finished(&self, episode: EpisodeKey) {
        let mut state = self.inner.lock();
        if state.delete_after_playing && state.index.get(episode).is_some() {
            tracing::info!(
                episode_id = episode.episode_id,
                "deleting a download after playing it"
            );
            self.inner.delete_locked(&mut state, episode);
        } else if let Some(entry) = state.index.get_mut(episode) {
            entry.episode.completed = true;
            entry.episode.listen_duration = Some(0);
        } else {
            return;
        }
        self.inner.publish(&mut state, true);
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        // A panic mid-update leaves the state usable; nothing in it can be half-written.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self, state: &mut State) {
        if let Err(e) = state.index.save(&self.dir) {
            tracing::warn!("couldn't save the downloads index: {e}");
        }
        state.positions_dirty = false;
        state.last_position_save = Some(Instant::now());
    }

    /// Sends the current state to subscribers; with `index_changed`, saves the index
    /// and rebuilds the finished list first.
    fn publish(&self, state: &mut State, index_changed: bool) {
        if index_changed {
            self.save(state);
            state.done = Arc::new(state.index.done.clone());
        }
        let snapshot = Snapshot {
            done: state.done.clone(),
            active: state
                .jobs
                .iter()
                .map(|j| Active {
                    episode: j.episode.clone(),
                    status: j.status.clone(),
                })
                .collect(),
            total_bytes: state.index.total_bytes(),
            dir: self.dir.clone(),
        };
        self.snapshot.send_replace(snapshot);
    }

    fn spawn_job(self: &Arc<Self>, state: &mut State, episode: Episode) {
        let id = state.next_job;
        state.next_job += 1;
        let task = tokio::spawn(run(self.clone(), id, episode.clone()));
        state.jobs.push(Job {
            id,
            episode,
            status: Status::Queued,
            task: Some(task.abort_handle()),
        });
    }

    /// Stops and forgets an unfinished download. Returns whether there was one.
    fn cancel_locked(&self, state: &mut State, key: EpisodeKey) -> bool {
        let was_pending = state.index.remove_pending(key);
        let Some(at) = state.jobs.iter().position(|j| j.episode.key() == key) else {
            return was_pending;
        };
        let job = state.jobs.remove(at);
        if let Some(task) = job.task {
            task.abort();
        }
        let part = self.part_path(key);
        remove_file(&part);
        fetch::forget(&part);
        tracing::debug!(episode_id = key.episode_id, "download cancelled");
        true
    }

    /// Removes a finished download and its files. Returns whether there was one.
    fn delete_locked(&self, state: &mut State, key: EpisodeKey) -> bool {
        let Some(entry) = state.index.remove(key) else {
            return false;
        };
        remove_file(&self.dir.join(&entry.file));
        if let Some(art) = &entry.artwork
            && !state.index.artwork_in_use(art)
        {
            remove_file(&self.dir.join(ART_DIR).join(art));
        }
        tracing::debug!(episode_id = key.episode_id, "download deleted");
        true
    }

    fn part_path(&self, key: EpisodeKey) -> PathBuf {
        self.dir
            .join(format!("{}{PART_SUFFIX}", index::file_stem(key)))
    }

    /// Updates a running job's status; false if it was cancelled meanwhile.
    fn set_status(&self, id: u64, status: Status) -> bool {
        let mut state = self.lock();
        let Some(job) = state.jobs.iter_mut().find(|j| j.id == id) else {
            return false;
        };
        job.status = status;
        self.publish(&mut state, false);
        true
    }

    /// Saves the episode's cover beside the downloads, so it shows offline.
    async fn save_artwork(&self, episode: &Episode) -> Option<String> {
        let url = episode.episode_artwork.trim();
        let artwork = self.artwork.as_ref().filter(|_| !url.is_empty())?;
        let name = art::cache_file_name(url);
        let path = self.dir.join(ART_DIR).join(&name);
        if path.is_file() {
            return Some(name);
        }
        match artwork.bytes(url).await {
            Ok(bytes) => match tokio::fs::write(&path, bytes).await {
                Ok(()) => Some(name),
                Err(e) => {
                    tracing::warn!("couldn't save a downloaded episode's cover: {e}");
                    None
                }
            },
            Err(e) => {
                tracing::debug!("no cover for a downloaded episode: {e}");
                None
            }
        }
    }
}

/// One download, from waiting its turn to its entry in the index.
async fn run(inner: Arc<Inner>, id: u64, episode: Episode) {
    let key = episode.key();
    let url = (inner.url_for)(&episode);
    if url.trim().is_empty() {
        inner.set_status(id, Status::Failed("this episode has no audio URL".into()));
        return;
    }
    let part = inner.part_path(key);
    let mut attempt = 0;
    let fetched = loop {
        // Held per attempt, so a download waiting to retry doesn't block others.
        let Ok(permit) = inner.permits.clone().acquire_owned().await else {
            return;
        };
        if !inner.set_status(
            id,
            Status::Downloading {
                received: 0,
                total: None,
            },
        ) {
            return;
        }
        let mut last = Instant::now() - PROGRESS_EVERY;
        let progress = |received: u64, total: Option<u64>| {
            if last.elapsed() >= PROGRESS_EVERY {
                last = Instant::now();
                inner.set_status(id, Status::Downloading { received, total });
            }
        };
        match fetch::fetch(&inner.http, &url, &part, progress).await {
            Ok(fetched) => break fetched,
            Err(e) if e.retryable && attempt < RETRY_DELAYS.len() => {
                tracing::warn!(
                    episode_id = key.episode_id,
                    "download interrupted ({}); retrying",
                    e.message
                );
                inner.set_status(id, Status::Queued);
                drop(permit);
                tokio::time::sleep(RETRY_DELAYS[attempt]).await;
                attempt += 1;
            }
            Err(e) => {
                tracing::warn!(
                    episode_id = key.episode_id,
                    "download failed: {}",
                    e.message
                );
                inner.set_status(id, Status::Failed(e.message));
                return;
            }
        }
    };

    let extension = index::extension_for(fetched.mime_type.as_deref(), &url);
    let file = index::audio_file_name(&episode, &extension);
    if let Err(e) = tokio::fs::rename(&part, inner.dir.join(&file)).await {
        tracing::warn!("couldn't move a finished download into place: {e}");
        inner.set_status(id, Status::Failed(format!("couldn't save the file: {e}")));
        return;
    }
    let artwork = inner.save_artwork(&episode).await;

    let mut state = inner.lock();
    let Some(at) = state.jobs.iter().position(|j| j.id == id) else {
        // Cancelled while finishing up.
        drop(state);
        remove_file(&inner.dir.join(&file));
        return;
    };
    let job = state.jobs.remove(at);
    state.index.insert(DownloadEntry {
        episode: job.episode,
        file,
        bytes: fetched.bytes,
        downloaded_at: chrono::Utc::now().timestamp(),
        artwork,
    });
    tracing::info!(
        episode_id = key.episode_id,
        bytes = fetched.bytes,
        "episode downloaded"
    );
    inner.publish(&mut state, true);
}

fn remove_file(path: &Path) {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => tracing::warn!("couldn't delete {}: {e}", path.display()),
    }
}

#[cfg(test)]
mod tests;
