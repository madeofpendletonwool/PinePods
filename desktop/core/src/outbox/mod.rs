//! Changes waiting for the server: listening progress, played, saved and queued.
//!
//! Everything goes through here, online or not. A change is written to disk first and
//! removed once the server has it, so being offline, the server going away mid-episode,
//! or quitting loses nothing. Progress carries when it was seen, and the server keeps
//! the newest observation of each episode, so a position from an offline afternoon
//! doesn't overwrite one another device made later.

pub mod store;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use tokio::sync::{Notify, watch};

use crate::api::{ApiError, ApiResult, EpisodeKey, PinepodsApi, ProgressUpdate};
pub use store::{Change, Entry, Progress, Store};

pub const FILE: &str = "outbox.json";

/// Waits between attempts while the server can't be reached.
const RETRY_DELAYS: [Duration; 5] = [
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(120),
];

const IDLE_CHECK: Duration = Duration::from_secs(60);

/// How many refusals to remember for [`Outbox::outcome`].
const REMEMBERED_REFUSALS: usize = 64;

/// Where the outbox's changes go. The API in use; a fake in tests.
#[async_trait]
pub trait Sink: Send + Sync {
    async fn progress(&self, sent_at: i64, updates: &[ProgressUpdate]) -> ApiResult<()>;
    async fn change(&self, change: &Change) -> ApiResult<()>;
}

/// Sends to the server, falling back to the older endpoints on a server from before
/// `/progress`.
pub struct ApiSink {
    api: Arc<dyn PinepodsApi>,
    old_server: AtomicBool,
}

impl ApiSink {
    pub fn new(api: Arc<dyn PinepodsApi>) -> Self {
        Self {
            api,
            old_server: AtomicBool::new(false),
        }
    }

    async fn progress_the_old_way(&self, updates: &[ProgressUpdate]) -> ApiResult<()> {
        for u in updates {
            let key = EpisodeKey {
                episode_id: u.episode_id,
                is_youtube: u.is_youtube,
            };
            self.api.record_listen_duration(key, u.position).await?;
            if u.finished {
                self.api.mark_completed(key).await?;
            }
        }
        // Minutes add up, so they go last: a refusal above sends the rest again.
        for u in updates {
            for _ in 0..(u.listened / 60.0).floor() as u32 {
                self.api.increment_listen_time().await?;
            }
        }
        Ok(())
    }
}

#[async_trait]
impl Sink for ApiSink {
    async fn progress(&self, sent_at: i64, updates: &[ProgressUpdate]) -> ApiResult<()> {
        if !self.old_server.load(Ordering::Relaxed) {
            match self.api.record_progress(sent_at, updates).await {
                Err(ApiError::Status {
                    status: 404 | 405, ..
                }) => {
                    tracing::info!("the server predates /progress; using the older endpoints");
                    self.old_server.store(true, Ordering::Relaxed);
                }
                other => return other,
            }
        }
        self.progress_the_old_way(updates).await
    }

    async fn change(&self, change: &Change) -> ApiResult<()> {
        let api = &self.api;
        match change {
            Change::Progress(_) => Ok(()),
            Change::Played { episode, played } => {
                if *played {
                    api.mark_completed(*episode).await
                } else {
                    api.mark_uncompleted(*episode).await
                }
            }
            Change::Saved { episode, saved } => {
                if *saved {
                    api.save_episode(*episode).await
                } else {
                    api.unsave_episode(*episode).await
                }
            }
            Change::Queued { episode, queued } => {
                if *queued {
                    api.queue_episode(*episode, None).await
                } else {
                    api.remove_from_queue(*episode).await
                }
            }
            Change::QueueTop { episode } => api.queue_bump(*episode).await,
        }
    }
}

/// What became of a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The server has it.
    Delivered,
    /// Still waiting for the server.
    Waiting,
    /// The server refused it, with this message; it won't be sent again.
    Refused(String),
}

/// How a flush ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Flushed {
    /// Nothing left to send.
    Done,
    /// The server couldn't be reached (or the key was refused); the rest waits.
    Stopped(String),
}

/// The handle. Cheap to clone.
#[derive(Clone)]
pub struct Outbox {
    inner: Arc<Inner>,
}

struct Inner {
    sink: Arc<dyn Sink>,
    /// Where the outbox is kept; `None` keeps it in memory only.
    path: Option<PathBuf>,
    store: Mutex<Store>,
    /// Keep everything and send nothing, as if the server were away.
    held: AtomicBool,
    refused: Mutex<VecDeque<(u64, String)>>,
    /// One flush at a time.
    flushing: tokio::sync::Mutex<()>,
    wake: Notify,
    waiting: watch::Sender<usize>,
}

impl Outbox {
    /// Opens the outbox kept at `path` (or in memory), without sending anything yet.
    pub fn open(sink: Arc<dyn Sink>, path: Option<PathBuf>) -> Self {
        let store = path.as_ref().map(load).unwrap_or_default();
        let (waiting, _) = watch::channel(store.len());
        Self {
            inner: Arc::new(Inner {
                sink,
                path,
                store: Mutex::new(store),
                held: AtomicBool::new(false),
                refused: Mutex::new(VecDeque::new()),
                flushing: tokio::sync::Mutex::new(()),
                wake: Notify::new(),
                waiting,
            }),
        }
    }

    /// Opens the outbox and keeps sending in the background: straight after each
    /// change, and again after a while when the server can't be reached. Must be
    /// called inside a Tokio runtime.
    pub fn start(sink: Arc<dyn Sink>, path: Option<PathBuf>) -> Self {
        let outbox = Self::open(sink, path);
        outbox.run();
        outbox
    }

    /// Starts sending in the background, as [`start`](Self::start) does.
    pub fn run(&self) {
        let weak = Arc::downgrade(&self.inner);
        tokio::spawn(async move {
            let mut failures = 0usize;
            loop {
                let Some(inner) = weak.upgrade() else { return };
                let outbox = Outbox { inner };
                if outbox.is_empty() {
                    // Wakes now and then to notice the outbox has been dropped.
                    let woken = outbox.inner.clone();
                    drop(outbox);
                    tokio::select! {
                        _ = woken.wake.notified() => {}
                        _ = tokio::time::sleep(IDLE_CHECK) => {}
                    }
                    continue;
                }
                match outbox.flush().await {
                    Flushed::Done => failures = 0,
                    Flushed::Stopped(why) => {
                        let delay = RETRY_DELAYS[failures.min(RETRY_DELAYS.len() - 1)];
                        failures += 1;
                        tracing::debug!(?delay, "changes wait for the server: {why}");
                        let woken = outbox.inner.clone();
                        drop(outbox);
                        tokio::select! {
                            _ = tokio::time::sleep(delay) => {}
                            _ = woken.wake.notified() => {}
                        }
                    }
                }
            }
        });
    }

    fn store(&self) -> MutexGuard<'_, Store> {
        // Every change to the store is whole by the time the lock is let go.
        self.inner
            .store
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Adds a change made now and sends it soon. Returns its id.
    pub fn push(&self, change: Change) -> u64 {
        self.push_at(change, now_ms())
    }

    /// Adds a change made at `at` (unix milliseconds).
    pub fn push_at(&self, change: Change, at: i64) -> u64 {
        let id = {
            let mut store = self.store();
            let id = store.push(change, at);
            self.persist(&store);
            id
        };
        self.inner.wake.notify_one();
        id
    }

    /// Changes not yet delivered.
    pub fn len(&self) -> usize {
        self.store().len()
    }

    pub fn is_empty(&self) -> bool {
        self.store().is_empty()
    }

    /// The number of changes waiting, as it changes.
    pub fn subscribe(&self) -> watch::Receiver<usize> {
        self.inner.waiting.subscribe()
    }

    /// Makes the queue changes still waiting to `order`, the queue as the server had it.
    pub fn apply_to_queue(&self, order: &mut Vec<EpisodeKey>) {
        for entry in &self.store().entries {
            let (episode, at) = match entry.change {
                Change::Queued { episode, queued } if queued => (episode, Some(order.len())),
                Change::Queued { episode, .. } => (episode, None),
                Change::QueueTop { episode } => (episode, Some(0)),
                _ => continue,
            };
            order.retain(|e| *e != episode);
            if let Some(at) = at {
                order.insert(at.min(order.len()), episode);
            }
        }
    }

    /// Tries to send now; a flush already running finishes first.
    pub fn retry(&self) {
        self.inner.wake.notify_one();
    }

    /// Holds everything back (`true`) as if the server were unreachable, or lets it go.
    pub fn hold(&self, held: bool) {
        self.inner.held.store(held, Ordering::Relaxed);
        if !held {
            self.retry();
        }
    }

    /// What became of the change `push` returned `id` for.
    pub fn outcome(&self, id: u64) -> Outcome {
        if self.store().contains(id) {
            return Outcome::Waiting;
        }
        let refused = self.inner.refused.lock().unwrap_or_else(|p| p.into_inner());
        match refused.iter().find(|(r, _)| *r == id) {
            Some((_, message)) => Outcome::Refused(message.clone()),
            None => Outcome::Delivered,
        }
    }

    /// Sends everything waiting, oldest first, until done or the server can't be
    /// reached. A change the server refuses outright is dropped and the rest go on.
    pub async fn flush(&self) -> Flushed {
        let _one_at_a_time = self.inner.flushing.lock().await;
        // The changes of a refused batch, to send again one by one.
        let mut alone: Vec<u64> = Vec::new();
        loop {
            if self.inner.held.load(Ordering::Relaxed) {
                return Flushed::Stopped("held back".into());
            }
            let mut batch = self.store().next_batch();
            if batch.first().is_some_and(|e| alone.contains(&e.id)) {
                batch.truncate(1);
            }
            let Some(first) = batch.first() else {
                return Flushed::Done;
            };
            let result = if matches!(first.change, Change::Progress(_)) {
                let updates: Vec<ProgressUpdate> =
                    batch.iter().filter_map(Entry::progress_update).collect();
                self.inner.sink.progress(now_ms(), &updates).await
            } else {
                self.inner.sink.change(&first.change).await
            };
            match result {
                Ok(()) => {
                    let mut store = self.store();
                    store.settle(&batch);
                    self.persist(&store);
                }
                Err(err) if err.is_transient() || matches!(err, ApiError::Unauthorized) => {
                    return Flushed::Stopped(err.to_string());
                }
                Err(_) if batch.len() > 1 => {
                    // One of them is the trouble; the others can still go.
                    alone = batch.iter().map(|e| e.id).collect();
                }
                Err(err) => {
                    let status = match &err {
                        ApiError::Status { status, .. } => Some(*status),
                        _ => None,
                    };
                    tracing::warn!(status, "the server refused a change; dropping it");
                    let ids: Vec<u64> = batch.iter().map(|e| e.id).collect();
                    {
                        let mut refused =
                            self.inner.refused.lock().unwrap_or_else(|p| p.into_inner());
                        for id in &ids {
                            refused.push_back((*id, err.to_string()));
                        }
                        while refused.len() > REMEMBERED_REFUSALS {
                            refused.pop_front();
                        }
                    }
                    let mut store = self.store();
                    store.drop_ids(&ids);
                    self.persist(&store);
                }
            }
        }
    }

    fn persist(&self, store: &Store) {
        self.inner.waiting.send_replace(store.len());
        let Some(path) = &self.inner.path else {
            return;
        };
        let result = serde_json::to_vec(store)
            .map_err(std::io::Error::other)
            .and_then(|json| {
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                crate::paths::write_private(path, &json)
            });
        if let Err(e) = result {
            tracing::warn!("couldn't save changes waiting for the server: {e}");
        }
    }
}

/// The outbox at `path`; empty if there's none, or it can't be read (kept aside as
/// `.bad` so nothing is silently overwritten).
fn load(path: &PathBuf) -> Store {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Store::default(),
        Err(e) => {
            tracing::warn!("couldn't read changes waiting for the server: {e}");
            return Store::default();
        }
    };
    match serde_json::from_slice(&bytes) {
        Ok(store) => store,
        Err(e) => {
            tracing::warn!("changes waiting for the server were unreadable; set aside: {e}");
            let _ = std::fs::rename(path, path.with_extension("bad"));
            Store::default()
        }
    }
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}
