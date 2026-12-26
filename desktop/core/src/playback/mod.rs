//! Playback core: one task that owns what's playing and keeps the server in step.
//!
//! [`Playback`] is the handle the UI and the now-playing socket use. It sends
//! commands to a controller task and reads a [`PlayerState`] snapshot back, so nothing
//! that renders ever waits on audio or the network.

pub mod sync;

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use thiserror::Error;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use crate::api::{
    ApiError, ApiResult, Episode, EpisodeKey, PinepodsApi, PlayDetails, QueueItem, SilenceTrim,
    SkipSegment,
};
use crate::audio::engine::{AudioEngine, EngineError, EngineEvent, TrackId};
use crate::audio::media::{Media, OpenError};
use crate::audio::skip::{SkipKind, SkipPlan};
use crate::audio::speed;
use crate::downloads::QueueMemory;
use crate::outbox::{self, Change, Outbox};
use crate::video::VideoFile;
use sync::{ProgressTracker, Save};

/// How often the controller samples the engine and advances the sync clock.
const TICK: Duration = Duration::from_millis(500);

/// A saved position this close to the end counts as finished, so playing the
/// episode again starts from the top instead of the last few seconds.
const RESTART_THRESHOLD: Duration = Duration::from_secs(15);

/// How long finishing an episode waits for the server before reading the queue.
const FINISH_SYNC_TIMEOUT: Duration = Duration::from_secs(10);

/// How long the server gets to say what plays next, and when it already failed to take
/// the finished report.
const NEXT_TIMEOUT: Duration = Duration::from_secs(20);
const NEXT_TIMEOUT_AWAY: Duration = Duration::from_secs(5);

/// How often the queue is looked up while playing, to know what's next if the server
/// goes away.
const QUEUE_LOOK: Duration = Duration::from_secs(5 * 60);

/// How long quitting waits for the final position save.
const SHUTDOWN_SYNC_TIMEOUT: Duration = Duration::from_secs(3);

/// Starting an episode waits this long for its podcast's speed and intro skip, so
/// they apply from the first second; a slow answer isn't worth a slower start.
const DETAILS_TIMEOUT: Duration = Duration::from_secs(3);

/// How long the engine may still say where it was after being told to seek.
const SEEK_SETTLES: Duration = Duration::from_millis(300);

/// The sound fades over the last seconds of the sleep timer.
const SLEEP_FADE: Duration = Duration::from_secs(10);

/// Waits before each attempt to reopen audio that failed to load or dropped out.
const RETRY_DELAYS: [Duration; 4] = if cfg!(test) {
    [Duration::from_millis(20); 4]
} else {
    [
        Duration::from_secs(1),
        Duration::from_secs(3),
        Duration::from_secs(10),
        Duration::from_secs(30),
    ]
};

/// Audio that plays this long after being reopened has recovered: the next drop
/// starts counting attempts again.
const RECOVERED: Duration = Duration::from_secs(10);

/// The most a tick counts for. Longer than this and the computer was asleep.
const MAX_TICK: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq)]
pub enum PlaybackState {
    Stopped,
    Loading,
    Playing,
    Paused,
    Error(String),
}

#[derive(Debug, Clone)]
pub struct PlayerState {
    pub current_episode: Option<Episode>,
    pub playback_state: PlaybackState,
    pub current_position: Duration,
    pub total_duration: Duration,
    pub volume: f32,
    pub speed: f32,
    /// Waiting on the network mid-episode; the audio is silent until data arrives.
    pub buffering: bool,
    /// Which attempt at reopening dropped audio is underway, if any.
    pub reconnecting: Option<u32>,
    pub skips: SkipInfo,
    /// The playlist this episode was started from; when it ends, the playlist's next
    /// episode plays instead of the queue's.
    pub playlist: Option<i64>,
    /// A live stream: no length, nowhere to seek, never finished.
    pub live: bool,
    /// The file playing, when it may have a picture to show.
    pub video: Option<VideoFile>,
    /// When the sleep timer goes off, if it's set.
    pub sleep: Option<Sleep>,
}

/// The sleep timer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sleep {
    /// Counts down while something plays.
    After(Duration),
    /// Stops when the episode ends instead of playing the next.
    EndOfEpisode,
}

#[derive(Debug, Clone, Default)]
pub struct SkipInfo {
    /// The podcast's trim-silence setting; `None` until known, or when the server
    /// doesn't support it.
    pub trim_silence: Option<bool>,
    /// Ranges in the current episode that will be skipped.
    pub ads: usize,
    pub silences: usize,
    /// The most recent jump, for a short-lived note on screen.
    pub last: Option<SkipNotice>,
}

#[derive(Debug, Clone, Copy)]
pub struct SkipNotice {
    pub kind: SkipKind,
    pub length: Duration,
    pub at: Instant,
}

#[derive(Debug, Clone)]
pub struct PlaybackConfig {
    /// Output device name; `None` for the system default.
    pub device: Option<String>,
    pub volume: f32,
}

/// Episodes saved on this computer, played from disk instead of streamed. Progress
/// still goes to the server; these hooks keep a local copy for offline use.
pub trait LocalAudio: Send + Sync {
    fn local_file(&self, episode: EpisodeKey) -> Option<PathBuf>;
    /// The position was just saved (or would have been, if offline).
    fn position_saved(&self, _episode: EpisodeKey, _seconds: f64) {}
    /// The episode played to the end.
    fn finished(&self, _episode: EpisodeKey) {}
    /// The episode, if it's here and not played yet.
    fn unplayed(&self, _episode: EpisodeKey) -> Option<Episode> {
        None
    }
    /// The server's queue, kept to carry on without it.
    fn queue_seen(&self, _queue: QueueMemory) {}
    fn last_queue(&self) -> Option<QueueMemory> {
        None
    }
}

#[derive(Debug, Error)]
#[error("the playback task has stopped")]
pub struct PlaybackClosed;

#[derive(Debug)]
enum Command {
    Play {
        episode: Box<Episode>,
        start: Option<Duration>,
        playlist: Option<i64>,
    },
    Pause,
    Resume,
    Stop,
    Seek(Duration),
    SkipForward(Duration),
    SkipBackward(Duration),
    SetVolume(f32),
    SetSpeed(f32),
    ToggleTrimSilence,
    PodcastSettingsChanged(i64),
    SetSleep(Option<Sleep>),
    Shutdown(oneshot::Sender<()>),
}

#[derive(Clone)]
pub struct Playback {
    commands: mpsc::UnboundedSender<Command>,
    state: watch::Receiver<PlayerState>,
}

impl Playback {
    /// Opens the audio device and starts the controller task. Must be called inside a
    /// Tokio runtime. `http` fetches episode audio, so it shouldn't have an overall
    /// request timeout. Episodes `local` has a file for play from that file.
    pub fn start(
        api: Arc<dyn PinepodsApi>,
        http: crate::net::Client,
        config: PlaybackConfig,
        local: Option<Arc<dyn LocalAudio>>,
        outbox: Outbox,
    ) -> Result<Self, EngineError> {
        let volume = config.volume.clamp(0.0, 1.0);
        let (engine_tx, engine_rx) = mpsc::unbounded_channel();
        let engine = AudioEngine::spawn(config.device, volume, engine_tx)?;
        let (state_tx, state) = watch::channel(PlayerState {
            current_episode: None,
            playback_state: PlaybackState::Stopped,
            current_position: Duration::ZERO,
            total_duration: Duration::ZERO,
            volume,
            speed: 1.0,
            buffering: false,
            reconnecting: None,
            skips: SkipInfo::default(),
            playlist: None,
            live: false,
            video: None,
            sleep: None,
        });
        let (commands, command_rx) = mpsc::unbounded_channel();
        let (internal_tx, internal_rx) = mpsc::unbounded_channel();

        let controller = Controller {
            api,
            http,
            local,
            outbox,
            engine,
            state: state_tx,
            tracker: ProgressTracker::new(),
            next_track: 0,
            current: None,
            opening: None,
            heard: HashMap::new(),
            queue_looked: None,
            sought: None,
            internal_tx,
        };
        tokio::spawn(controller.run(command_rx, engine_rx, internal_rx));
        Ok(Self { commands, state })
    }

    pub fn get_state(&self) -> PlayerState {
        self.state.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<PlayerState> {
        self.state.clone()
    }

    pub fn play_episode(&self, episode: Episode) -> Result<(), PlaybackClosed> {
        self.send(Command::Play {
            episode: Box::new(episode),
            start: None,
            playlist: None,
        })
    }

    /// Plays an episode as part of a playlist, the way the web app does: it isn't
    /// moved up the queue, and when it ends the playlist's next episode follows. Once
    /// the playlist runs out, the queue takes over again.
    pub fn play_from_playlist(
        &self,
        episode: Episode,
        playlist_id: i64,
    ) -> Result<(), PlaybackClosed> {
        self.send(Command::Play {
            episode: Box::new(episode),
            start: None,
            playlist: Some(playlist_id),
        })
    }

    /// Plays an episode from `start` instead of its saved position, for picking up
    /// where another device left off.
    pub fn play_episode_from(
        &self,
        episode: Episode,
        start: Duration,
    ) -> Result<(), PlaybackClosed> {
        self.send(Command::Play {
            episode: Box::new(episode),
            start: Some(start),
            playlist: None,
        })
    }

    pub fn pause(&self) -> Result<(), PlaybackClosed> {
        self.send(Command::Pause)
    }

    pub fn resume(&self) -> Result<(), PlaybackClosed> {
        self.send(Command::Resume)
    }

    pub fn toggle_play_pause(&self) -> Result<(), PlaybackClosed> {
        match self.state.borrow().playback_state {
            PlaybackState::Playing => self.pause(),
            _ => self.resume(),
        }
    }

    pub fn stop(&self) -> Result<(), PlaybackClosed> {
        self.send(Command::Stop)
    }

    pub fn seek(&self, position: Duration) -> Result<(), PlaybackClosed> {
        self.send(Command::Seek(position))
    }

    pub fn skip_forward(&self, by: Duration) -> Result<(), PlaybackClosed> {
        self.send(Command::SkipForward(by))
    }

    pub fn skip_backward(&self, by: Duration) -> Result<(), PlaybackClosed> {
        self.send(Command::SkipBackward(by))
    }

    pub fn set_volume(&self, volume: f32) -> Result<(), PlaybackClosed> {
        self.send(Command::SetVolume(volume))
    }

    /// Tempo only; pitch stays put. Clamped to 0.5×–3×.
    pub fn set_speed(&self, speed: f32) -> Result<(), PlaybackClosed> {
        self.send(Command::SetSpeed(speed))
    }

    /// Flips the current podcast's trim-silence setting, here and on the server.
    pub fn toggle_trim_silence(&self) -> Result<(), PlaybackClosed> {
        self.send(Command::ToggleTrimSilence)
    }

    /// Sets the sleep timer, or takes it off.
    pub fn set_sleep(&self, sleep: Option<Sleep>) -> Result<(), PlaybackClosed> {
        self.send(Command::SetSleep(sleep))
    }

    /// A podcast's speed, intro/outro skips or trim-silence setting changed on the
    /// server; if one of its episodes is playing, they apply now.
    pub fn podcast_settings_changed(&self, podcast_id: i64) -> Result<(), PlaybackClosed> {
        self.send(Command::PodcastSettingsChanged(podcast_id))
    }

    /// Saves the current position and stops audio. Waits for the save, bounded by a
    /// short timeout so quitting never hangs on a dead server.
    pub async fn shutdown(&self) {
        let (tx, rx) = oneshot::channel();
        if self.send(Command::Shutdown(tx)).is_ok() {
            let _ = rx.await;
        }
    }

    fn send(&self, command: Command) -> Result<(), PlaybackClosed> {
        self.commands.send(command).map_err(|_| PlaybackClosed)
    }
}

/// What's loaded (or loading) right now.
struct Current {
    episode: Episode,
    track: TrackId,
    /// Stays the same when dropped audio is reopened as a new track.
    play: TrackId,
    /// False until the engine reports the track decoded and in place.
    started: bool,
    /// Whether the user wants sound. Separate from the engine's state so a pause while
    /// loading still applies once it lands.
    paused: bool,
    /// Where to begin once loaded; follows seeks made while loading.
    start_at: Duration,
    /// `start_at` was asked for, so the server's saved position doesn't replace it.
    start_chosen: bool,
    /// History, play count and the queue bump happen once per play, not per reconnect.
    announced: bool,
    /// A speed picked while loading wins over the podcast's saved one.
    speed_chosen: bool,
    details: PlayDetails,
    details_known: bool,
    segments: Vec<SkipSegment>,
    skips_known: bool,
    trim: Option<SilenceTrim>,
    retries: u32,
    /// How long it has played since it was last opened.
    steady: Duration,
    playlist: Option<i64>,
}

/// Where this computer last left an episode. Lists hold on to episodes as they were
/// when the page opened, and the server may not have the last save yet.
#[derive(Default)]
struct Heard {
    position: Duration,
    finished: bool,
    /// Every position known to be older than `position`. Anything else came from
    /// another device since.
    older: HashSet<i64>,
}

/// What the server knows about an episode when it's opened.
struct Known {
    details: Option<PlayDetails>,
    /// The episode with its current position.
    episode: Option<Episode>,
}

/// Results from background work, tagged with the track or play they were for so late
/// answers about a replaced episode are dropped.
enum Internal {
    Opened {
        track: TrackId,
        result: Result<Media, OpenError>,
        known: Known,
    },
    Skips {
        play: TrackId,
        /// `None` when the server couldn't be asked.
        segments: Option<Vec<SkipSegment>>,
        trim: Option<SilenceTrim>,
    },
    Retry {
        track: TrackId,
    },
    /// The podcast's settings, fetched again after they changed.
    Settings {
        play: TrackId,
        details: Option<PlayDetails>,
        trim: Option<SilenceTrim>,
    },
    Next {
        after: TrackId,
        episode: Option<Episode>,
        playlist: Option<i64>,
    },
}

struct Controller {
    api: Arc<dyn PinepodsApi>,
    http: crate::net::Client,
    local: Option<Arc<dyn LocalAudio>>,
    /// Progress goes here first, so none is lost while the server is away.
    outbox: Outbox,
    engine: AudioEngine,
    state: watch::Sender<PlayerState>,
    tracker: ProgressTracker,
    next_track: TrackId,
    current: Option<Current>,
    opening: Option<JoinHandle<()>>,
    heard: HashMap<EpisodeKey, Heard>,
    /// When the queue was last looked up.
    queue_looked: Option<Instant>,
    /// The last seek, until the engine has caught up with it.
    sought: Option<(TrackId, Duration, Instant)>,
    internal_tx: mpsc::UnboundedSender<Internal>,
}

impl Controller {
    async fn run(
        mut self,
        mut commands: mpsc::UnboundedReceiver<Command>,
        mut engine_events: mpsc::UnboundedReceiver<EngineEvent>,
        mut internal: mpsc::UnboundedReceiver<Internal>,
    ) {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut last_tick = Instant::now();

        loop {
            tokio::select! {
                command = commands.recv() => match command {
                    Some(Command::Shutdown(done)) => {
                        self.shutdown().await;
                        let _ = done.send(());
                        return;
                    }
                    Some(command) => self.handle(command),
                    // Every handle dropped without a shutdown: still save where we were.
                    None => {
                        self.shutdown().await;
                        return;
                    }
                },
                Some(event) = engine_events.recv() => self.on_engine_event(event),
                Some(message) = internal.recv() => self.on_internal(message),
                _ = tick.tick() => {
                    let now = Instant::now();
                    self.on_tick((now - last_tick).min(MAX_TICK));
                    last_tick = now;
                }
            }
        }
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::Play {
                episode,
                start,
                playlist,
            } => self.play(*episode, start, playlist),
            Command::Pause => self.set_paused(true),
            Command::Resume => self.resume(),
            Command::Stop => self.stop(),
            Command::Seek(position) => self.seek_to(position),
            Command::SkipForward(by) => {
                let target = self.position() + by;
                self.seek_to(target);
            }
            Command::SkipBackward(by) => {
                let target = self.position().saturating_sub(by);
                self.seek_to(target);
            }
            Command::SetVolume(volume) => {
                let volume = volume.clamp(0.0, 1.0);
                self.engine.set_volume(volume);
                self.state.send_modify(|s| s.volume = volume);
            }
            Command::SetSpeed(speed) => self.set_speed(speed),
            Command::ToggleTrimSilence => self.toggle_trim_silence(),
            Command::PodcastSettingsChanged(podcast_id) => self.refetch_settings(podcast_id),
            Command::SetSleep(sleep) => {
                self.volume_before_sleep();
                self.state.send_modify(|s| s.sleep = sleep);
            }
            Command::Shutdown(_) => unreachable!("handled in run"),
        }
    }

    fn play(&mut self, episode: Episode, start: Option<Duration>, playlist: Option<i64>) {
        self.checkpoint();
        self.cancel_loading();

        let track = self.new_track();
        let start_at = start.unwrap_or_else(|| self.resume_at(&episode));
        tracing::info!(
            episode_id = episode.episode_id,
            start = start_at.as_secs(),
            "loading episode"
        );

        self.state.send_modify(|s| {
            s.current_episode = Some(episode.clone());
            s.playback_state = PlaybackState::Loading;
            s.current_position = start_at;
            s.total_duration = Duration::from_secs(episode.episode_duration.max(0) as u64);
            s.buffering = false;
            s.reconnecting = None;
            s.skips = SkipInfo::default();
            s.playlist = playlist;
            s.live = false;
            s.video = None;
        });
        self.tracker.reset_episode();
        self.open(track, &episode, true, start.is_none());
        self.fetch_skips(track, &episode);
        self.current = Some(Current {
            episode,
            track,
            play: track,
            started: false,
            paused: false,
            start_at,
            start_chosen: start.is_some(),
            announced: false,
            speed_chosen: false,
            details: PlayDetails::default(),
            details_known: false,
            segments: Vec::new(),
            skips_known: false,
            trim: None,
            retries: 0,
            steady: Duration::ZERO,
            playlist,
        });
    }

    /// Where to start an episode seen as `episode`: where it was left here, unless
    /// it has been played somewhere else since.
    fn resume_at(&self, episode: &Episode) -> Duration {
        let Some(heard) = self.heard.get(&episode.key()) else {
            return resume_position(episode);
        };
        if !heard.older.contains(&episode.listen_duration.unwrap_or(0)) {
            return resume_position(episode);
        }
        resume_position(&Episode {
            listen_duration: Some(heard.position.as_secs() as i64),
            episode_duration: episode.episode_duration,
            completed: heard.finished,
            ..Default::default()
        })
    }

    fn remember(&mut self, key: EpisodeKey, position: Duration, finished: bool) {
        let heard = self.heard.entry(key).or_default();
        heard.position = position;
        heard.finished = finished;
        heard.older.insert(position.as_secs() as i64);
    }

    fn new_track(&mut self) -> TrackId {
        let track = self.next_track;
        self.next_track += 1;
        track
    }

    /// Stops whatever is playing or still opening.
    fn cancel_loading(&mut self) {
        self.engine.stop();
        if let Some(task) = self.opening.take() {
            task.abort();
        }
    }

    /// Opens the audio in the background; with `with_details`, also the podcast's
    /// speed and intro skip, and with `with_position`, the saved position.
    fn open(&mut self, track: TrackId, episode: &Episode, with_details: bool, with_position: bool) {
        let url = playback_url(self.api.as_ref(), episode);
        let file = self
            .local
            .as_ref()
            .and_then(|local| local.local_file(episode.key()));
        let details_for = with_details
            .then_some(episode.podcast_id)
            .flatten()
            .map(|podcast_id| (podcast_id, episode.is_youtube));
        let position_for = with_position.then(|| episode.key());
        let outbox = self.outbox.clone();
        let api = self.api.clone();
        let http = self.http.clone();
        let tx = self.internal_tx.clone();
        self.opening = Some(tokio::spawn(async move {
            let details = async {
                let (podcast_id, is_youtube) = details_for?;
                let fetch = api.get_play_details(podcast_id, is_youtube);
                match tokio::time::timeout(DETAILS_TIMEOUT, fetch).await {
                    Ok(Ok(details)) => Some(details),
                    Ok(Err(err)) => {
                        tracing::warn!("couldn't get the podcast's playback settings: {err}");
                        None
                    }
                    Err(_) => {
                        tracing::warn!("timed out getting the podcast's playback settings");
                        None
                    }
                }
            };
            let saved = async {
                let key = position_for?;
                let fetch = async {
                    // The server is only worth asking once it has what's waiting here.
                    if outbox.flush().await != outbox::Flushed::Done {
                        return None;
                    }
                    api.get_episode_metadata(key)
                        .await
                        .inspect_err(|err| {
                            tracing::debug!("couldn't check the saved position: {err}")
                        })
                        .ok()
                };
                tokio::time::timeout(DETAILS_TIMEOUT, fetch)
                    .await
                    .ok()
                    .flatten()
            };
            let media = async {
                if let Some(path) = file {
                    match Media::open_file(&path) {
                        Ok(media) => {
                            tracing::debug!("playing the downloaded file");
                            return Ok(media);
                        }
                        Err(err) => tracing::warn!("{}; streaming instead", err.message),
                    }
                }
                if url.is_empty() {
                    return Err(OpenError {
                        message: "this episode has no audio URL".into(),
                        retryable: false,
                    });
                }
                Media::open_http(&http, &url).await
            };
            let (result, details, episode) = tokio::join!(media, details, saved);
            let _ = tx.send(Internal::Opened {
                track,
                result,
                known: Known { details, episode },
            });
        }));
    }

    /// Fetches the server-detected skip ranges and the podcast's trim-silence setting.
    /// Both arrive after playback starts and apply from then on.
    fn fetch_skips(&self, play: TrackId, episode: &Episode) {
        // Detection only runs on podcast episodes, and YouTube ids would collide with
        // podcast episode ids on this endpoint.
        if episode.is_youtube {
            return;
        }
        let api = self.api.clone();
        let tx = self.internal_tx.clone();
        let episode_id = episode.episode_id;
        let podcast_id = episode.podcast_id;
        tokio::spawn(async move {
            let segments = async {
                match api.get_skip_segments(episode_id).await {
                    Ok(segments) => Some(segments),
                    // Servers from before skip detection don't have the endpoint.
                    Err(ApiError::Status { status: 404, .. }) => Some(Vec::new()),
                    Err(err) => {
                        tracing::warn!("couldn't get the episode's skip segments: {err}");
                        None
                    }
                }
            };
            let trim = async {
                match api.get_silence_trim(podcast_id?).await {
                    Ok(trim) => Some(trim),
                    Err(ApiError::Status { status: 404, .. }) => None,
                    Err(err) => {
                        tracing::warn!("couldn't get the podcast's trim-silence setting: {err}");
                        None
                    }
                }
            };
            let (segments, trim) = tokio::join!(segments, trim);
            let _ = tx.send(Internal::Skips {
                play,
                segments,
                trim,
            });
        });
    }

    fn on_internal(&mut self, message: Internal) {
        match message {
            Internal::Opened {
                track,
                result,
                known,
            } => self.on_opened(track, result, known),
            Internal::Skips {
                play,
                segments,
                trim,
            } => {
                let Some(current) = self.current.as_mut().filter(|c| c.play == play) else {
                    return;
                };
                if let Some(segments) = segments {
                    current.segments = segments;
                    current.skips_known = true;
                }
                current.trim = trim.or(current.trim);
                self.apply_skips();
            }
            Internal::Settings {
                play,
                details,
                trim,
            } => self.on_settings(play, details, trim),
            Internal::Retry { track } => {
                let Some(current) = self.current.as_ref().filter(|c| c.track == track) else {
                    return;
                };
                let episode = current.episode.clone();
                let play = current.play;
                let with_details = !current.details_known;
                let with_position = !current.start_chosen && !current.announced;
                if !current.skips_known {
                    self.fetch_skips(play, &episode);
                }
                let next = self.new_track();
                if let Some(current) = self.current.as_mut() {
                    current.track = next;
                }
                self.open(next, &episode, with_details, with_position);
            }
            Internal::Next {
                after,
                episode,
                playlist,
            } => {
                let still_finished = self
                    .current
                    .as_ref()
                    .is_some_and(|c| c.track == after && !c.started)
                    && self.state.borrow().playback_state == PlaybackState::Stopped;
                match episode {
                    Some(episode) if still_finished => {
                        tracing::info!(
                            episode_id = episode.episode_id,
                            playlist,
                            "playing what's next"
                        );
                        self.play(episode, None, playlist);
                    }
                    _ => {}
                }
            }
        }
    }

    fn on_opened(&mut self, track: TrackId, result: Result<Media, OpenError>, known: Known) {
        if self.current.as_ref().is_none_or(|c| c.track != track) {
            return;
        }
        let saved_at = known.episode.map(|saved| {
            let at = self.resume_at(&saved);
            (at, saved.listen_duration.unwrap_or(0))
        });
        let Some(current) = self.current.as_mut() else {
            return;
        };
        self.opening = None;
        if let Some((at, _)) = saved_at.filter(|_| !current.start_chosen) {
            current.start_at = at;
            self.state.send_modify(|s| s.current_position = at);
        }
        let (key, start_at) = (current.episode.key(), current.start_at);
        let listed = current.episode.listen_duration.unwrap_or(0);
        self.remember(key, start_at, false);
        if let Some(heard) = self.heard.get_mut(&key) {
            heard.older.insert(listed);
            heard
                .older
                .extend(saved_at.map(|(_, listen_duration)| listen_duration));
        }
        let Some(current) = self.current.as_mut() else {
            return;
        };
        if let Some(details) = known.details {
            current.details_known = true;
            current.details = details;
            // Same as the web player: the intro skip only moves the start forward.
            let intro = Duration::from_secs(details.start_skip.max(0) as u64);
            if current.start_at < intro {
                current.start_at = intro;
                self.state.send_modify(|s| s.current_position = intro);
            }
            if !current.speed_chosen {
                let speed = speed::clamp(details.playback_speed as f32);
                self.state.send_modify(|s| s.speed = speed);
            }
        }
        match result {
            Ok(mut media) => {
                let speed = self.state.borrow().speed;
                let (start_at, paused) = (current.start_at, current.paused);
                let video = media.video.take().filter(|_| !current.details.audio_only);
                self.state.send_modify(|s| s.video = video);
                let plan = self.skip_plan();
                self.engine
                    .load(track, media, start_at, paused, speed, plan);
            }
            Err(err) => self.on_failure(track, err.message, None, err.retryable),
        }
    }

    fn on_engine_event(&mut self, event: EngineEvent) {
        match event {
            EngineEvent::Loaded {
                track,
                duration,
                live,
            } => {
                let Some(current) = self.current.as_mut().filter(|c| c.track == track) else {
                    return;
                };
                current.started = true;
                current.steady = Duration::ZERO;
                let paused = current.paused;
                let start_at = current.start_at;
                let key = current.episode.key();
                let from_playlist = current.playlist.is_some();
                let announce = !std::mem::replace(&mut current.announced, true);
                self.state.send_modify(|s| {
                    s.playback_state = if paused {
                        PlaybackState::Paused
                    } else {
                        PlaybackState::Playing
                    };
                    s.current_position = if live { Duration::ZERO } else { start_at };
                    s.reconnecting = None;
                    s.live = live;
                    if live {
                        s.total_duration = Duration::ZERO;
                    }
                    if let Some(d) = duration.filter(|d| !d.is_zero()) {
                        s.total_duration = d;
                    }
                });
                // The outro skip is measured from the end, which may only be known now.
                self.apply_skips();
                if announce {
                    let start_at = if live { Duration::ZERO } else { start_at };
                    self.on_started(key, start_at, !from_playlist);
                    self.look_at_queue();
                }
            }
            EngineEvent::Finished { track } => {
                let Some(current) = self.current.as_mut().filter(|c| c.track == track) else {
                    return;
                };
                current.started = false;
                let key = current.episode.key();
                // A station went off the air: that isn't listening to the end.
                if self.state.borrow().live {
                    tracing::info!("the live stream ended");
                    self.state.send_modify(|s| {
                        s.playback_state = PlaybackState::Stopped;
                        s.buffering = false;
                    });
                    return;
                }
                let podcast = current.episode.podcast_id;
                let playlist = current.playlist;
                let end = self.state.borrow().total_duration;
                let listened = self.tracker.on_checkpoint(end).map_or(0.0, |s| s.listened);
                tracing::info!(episode_id = key.episode_id, "episode finished");
                self.remember(key, end, true);
                if let Some(local) = &self.local {
                    local.finished(key);
                }
                let asleep = self.state.borrow().sleep == Some(Sleep::EndOfEpisode);
                self.state.send_modify(|s| {
                    s.playback_state = PlaybackState::Stopped;
                    s.current_position = end;
                    s.buffering = false;
                    if asleep {
                        s.sleep = None;
                    }
                });
                self.outbox.push(Change::Progress(outbox::Progress {
                    episode: key,
                    position: end.as_secs_f64().floor(),
                    listened,
                    duration: (!end.is_zero()).then_some(end.as_secs_f64()),
                    finished: true,
                    downloaded: self.is_local(key),
                }));
                self.finish_and_advance(track, key, podcast, playlist, asleep);
            }
            EngineEvent::Failed {
                track,
                message,
                position,
                retryable,
            } => self.on_failure(track, message, Some(position), retryable),
            EngineEvent::SeekFailed { track, message } => {
                if self.current.as_ref().is_some_and(|c| c.track == track) {
                    tracing::warn!("seek failed: {message}");
                }
            }
            EngineEvent::Skipped { track, range } => {
                if self.current.as_ref().is_some_and(|c| c.track == track) {
                    tracing::debug!(
                        kind = ?range.kind,
                        from = range.start.as_secs(),
                        to = range.end.as_secs(),
                        "skipped"
                    );
                    self.state.send_modify(|s| {
                        s.skips.last = Some(SkipNotice {
                            kind: range.kind,
                            length: range.end - range.start,
                            at: Instant::now(),
                        });
                    });
                }
            }
        }
    }

    /// Opening or reading failed: try again a few times with growing waits, resuming
    /// where the audio stopped, before giving up and showing the error.
    fn on_failure(
        &mut self,
        track: TrackId,
        message: String,
        position: Option<Duration>,
        retryable: bool,
    ) {
        // The decoder reads ahead of what's audible; resume from what the listener
        // actually heard.
        let heard = self.engine_position(track).or(position);
        let Some(current) = self.current.as_mut().filter(|c| c.track == track) else {
            return;
        };
        let was_started = std::mem::replace(&mut current.started, false);
        if was_started && let Some(position) = heard {
            current.start_at = position;
        }
        let delay = RETRY_DELAYS.get(current.retries as usize).copied();
        match delay.filter(|_| retryable) {
            Some(delay) => {
                current.retries += 1;
                let attempt = current.retries;
                tracing::warn!(
                    "{message}; retrying in {}s (attempt {attempt})",
                    delay.as_secs()
                );
                let start_at = current.start_at;
                self.state.send_modify(|s| {
                    s.playback_state = PlaybackState::Loading;
                    s.current_position = start_at;
                    s.reconnecting = Some(attempt);
                });
                let tx = self.internal_tx.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(delay).await;
                    let _ = tx.send(Internal::Retry { track });
                });
            }
            None => {
                tracing::warn!("{message}");
                self.state.send_modify(|s| {
                    s.playback_state = PlaybackState::Error(message);
                    s.buffering = false;
                    s.reconnecting = None;
                });
            }
        }
    }

    /// Saves the end of the episode, marks it played, then starts what's next the way
    /// every client does: the playlist's next episode if it came from one, else the
    /// podcast's next newer one if it's set to carry on, else the queue's unless the
    /// account turned that off. Without the server, the queue's next one that's on this
    /// computer. With `asleep`, nothing.
    fn finish_and_advance(
        &self,
        track: TrackId,
        key: EpisodeKey,
        podcast: Option<i64>,
        playlist: Option<i64>,
        asleep: bool,
    ) {
        let api = self.api.clone();
        let outbox = self.outbox.clone();
        let local = self.local.clone();
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            // The finished report also takes the episode out of the queue, so it has to
            // land before the queue is read.
            let sent = tokio::time::timeout(FINISH_SYNC_TIMEOUT, outbox.flush()).await;
            if let Ok(outbox::Flushed::Stopped(why)) = &sent {
                tracing::debug!("the finished episode waits for the server: {why}");
            }
            if asleep {
                return;
            }
            let patience = match sent {
                Ok(outbox::Flushed::Done) => NEXT_TIMEOUT,
                _ => NEXT_TIMEOUT_AWAY,
            };
            let asked = what_plays_next(api.as_ref(), key, podcast, playlist);
            let next = match tokio::time::timeout(patience, asked).await {
                Ok(Ok(next)) => next,
                unknown => {
                    if let Ok(Err(err)) = unknown {
                        tracing::warn!("couldn't ask what plays next: {err}");
                    }
                    local
                        .and_then(|local| next_local(local.as_ref(), &outbox, key))
                        .map(|episode| (episode, None))
                }
            };
            if let Some((episode, playlist)) = next {
                let _ = tx.send(Internal::Next {
                    after: track,
                    episode: Some(episode),
                    playlist,
                });
            }
        });
    }

    /// The same bookkeeping the web and mobile apps do when an episode starts. An
    /// episode from a playlist isn't moved up the queue.
    fn on_started(&self, key: EpisodeKey, start_at: Duration, bump_queue: bool) {
        let secs = start_at.as_secs_f64();
        self.call("record the play in history", move |api| async move {
            // History resets the saved position to 0, so put it back straight away
            // rather than waiting for the first periodic save.
            api.record_history(key).await?;
            api.record_listen_duration(key, secs).await
        });
        self.call("count the play", |api| async move {
            api.increment_played().await
        });
        if !bump_queue {
            return;
        }
        self.call(
            "move the episode to the top of the queue",
            move |api| async move {
                match api.queue_bump(key).await {
                    // Servers older than the now-playing release don't have this endpoint.
                    Err(ApiError::Status { status: 404, .. }) => Ok(()),
                    other => other,
                }
            },
        );
    }

    /// Looks up the queue and keeps it, for when the server is away at the end of this
    /// episode.
    fn look_at_queue(&mut self) {
        self.queue_looked = Some(Instant::now());
        let Some(local) = self.local.clone() else {
            return;
        };
        self.call("look at the queue", move |api| async move {
            let carry_on = queue_carries_on(api.as_ref()).await?;
            let queue = api.get_queue().await?;
            let order = queue.iter().map(|item| item.key()).collect();
            local.queue_seen(QueueMemory { order, carry_on });
            Ok(())
        });
    }

    fn on_tick(&mut self, elapsed: Duration) {
        let Some(current) = self.current.as_mut().filter(|c| c.started) else {
            return;
        };
        let mut status = self.engine.status();
        if status.track != Some(current.track) {
            return;
        }
        let (track, paused) = (current.track, current.paused);
        if !paused && !status.buffering {
            current.steady += elapsed;
            if current.steady >= RECOVERED {
                current.retries = 0;
            }
        }
        let look = self
            .queue_looked
            .is_none_or(|at| at.elapsed() >= QUEUE_LOOK);
        if look && !paused {
            self.look_at_queue();
        }
        if let Some(position) = self.engine_position(track) {
            status.position = position;
        }
        self.state.send_modify(|s| {
            s.current_position = status.position;
            s.buffering = status.buffering;
            if !matches!(s.playback_state, PlaybackState::Error(_)) {
                s.playback_state = if paused {
                    PlaybackState::Paused
                } else {
                    PlaybackState::Playing
                };
            }
        });
        if !paused {
            self.count_down(elapsed);
        }
        if !paused
            && !status.paused
            && !status.buffering
            && !self.state.borrow().live
            && let Some(save) = self.tracker.on_playing(elapsed, status.position)
        {
            self.sync(save);
        }
    }

    /// Runs the sleep timer, fading out at the end of it.
    fn count_down(&mut self, elapsed: Duration) {
        let Some(Sleep::After(left)) = self.state.borrow().sleep else {
            return;
        };
        let left = left.saturating_sub(elapsed);
        if left.is_zero() {
            tracing::info!("the sleep timer ran out");
            self.state.send_modify(|s| s.sleep = None);
            self.set_paused(true);
            self.volume_before_sleep();
            return;
        }
        self.state
            .send_modify(|s| s.sleep = Some(Sleep::After(left)));
        if left < SLEEP_FADE {
            let volume = self.state.borrow().volume;
            self.engine
                .set_volume(volume * left.div_duration_f32(SLEEP_FADE));
        }
    }

    /// Undoes a sleep timer's fade.
    fn volume_before_sleep(&self) {
        self.engine.set_volume(self.state.borrow().volume);
    }

    fn resume(&mut self) {
        match self.current.as_ref() {
            Some(c)
                if c.started || self.state.borrow().playback_state == PlaybackState::Loading =>
            {
                self.set_paused(false)
            }
            // Finished, stopped or failed: start the same episode again.
            Some(c) => {
                let episode = c.episode.clone();
                let position = self.position();
                let total = self.state.borrow().total_duration;
                let finished = !total.is_zero() && position + RESTART_THRESHOLD >= total;
                let start = if finished { Duration::ZERO } else { position };
                let playlist = c.playlist;
                self.play(episode, Some(start), playlist);
            }
            None => {}
        }
    }

    fn set_paused(&mut self, paused: bool) {
        let Some(current) = self.current.as_mut() else {
            return;
        };
        current.paused = paused;
        if !current.started {
            return;
        }
        if paused {
            self.engine.pause();
            self.checkpoint();
        } else {
            self.engine.play();
        }
        self.state.send_modify(|s| {
            s.playback_state = if paused {
                PlaybackState::Paused
            } else {
                PlaybackState::Playing
            };
        });
    }

    fn stop(&mut self) {
        self.checkpoint();
        self.cancel_loading();
        if let Some(current) = self.current.as_mut() {
            current.started = false;
            // A retry timer still running shouldn't restart what the user stopped.
            current.track = TrackId::MAX;
            current.play = TrackId::MAX;
            current.retries = 0;
        }
        self.state.send_modify(|s| {
            s.playback_state = PlaybackState::Stopped;
            s.buffering = false;
            s.reconnecting = None;
        });
    }

    fn seek_to(&mut self, target: Duration) {
        if self.state.borrow().live {
            return;
        }
        let total = self.state.borrow().total_duration;
        let target = if total.is_zero() {
            target
        } else {
            target.min(total)
        };
        let Some(current) = self.current.as_mut() else {
            return;
        };
        let started = current.started;
        if started {
            self.engine.seek(target);
            self.sought = Some((current.track, target, Instant::now()));
        } else {
            current.start_at = target;
            current.start_chosen = true;
        }
        self.state.send_modify(|s| s.current_position = target);
        if started {
            self.checkpoint();
        }
    }

    fn set_speed(&mut self, speed: f32) {
        let speed = speed::clamp(speed);
        self.state.send_modify(|s| s.speed = speed);
        if let Some(current) = self.current.as_mut() {
            current.speed_chosen = true;
            if current.started {
                self.engine.set_speed(speed);
            }
        }
    }

    fn refetch_settings(&self, podcast_id: i64) {
        let Some(current) = self
            .current
            .as_ref()
            .filter(|c| c.episode.podcast_id == Some(podcast_id))
        else {
            return;
        };
        let (play, is_youtube) = (current.play, current.episode.is_youtube);
        let api = self.api.clone();
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            let (details, trim) =
                tokio::join!(api.get_play_details(podcast_id, is_youtube), async {
                    if is_youtube {
                        return None;
                    }
                    api.get_silence_trim(podcast_id).await.ok()
                });
            let details = details
                .inspect_err(|err| tracing::warn!("couldn't get the podcast's settings: {err}"))
                .ok();
            let _ = tx.send(Internal::Settings {
                play,
                details,
                trim,
            });
        });
    }

    /// The playing podcast's settings changed: the speed, outro skip and trim apply
    /// from here on. The intro skip only matters at the start, so it waits.
    fn on_settings(
        &mut self,
        play: TrackId,
        details: Option<PlayDetails>,
        trim: Option<SilenceTrim>,
    ) {
        let Some(current) = self.current.as_mut().filter(|c| c.play == play) else {
            return;
        };
        if let Some(trim) = trim {
            current.trim = Some(trim);
        }
        if let Some(details) = details {
            let speed_changed = details.playback_speed != current.details.playback_speed;
            current.details = details;
            if speed_changed {
                let speed = speed::clamp(details.playback_speed as f32);
                current.speed_chosen = true;
                let started = current.started;
                self.state.send_modify(|s| s.speed = speed);
                if started {
                    self.engine.set_speed(speed);
                }
            }
        }
        self.apply_skips();
    }

    fn toggle_trim_silence(&mut self) {
        let Some(current) = self.current.as_mut() else {
            return;
        };
        let (Some(podcast_id), Some(trim)) = (current.episode.podcast_id, current.trim.as_mut())
        else {
            return;
        };
        trim.enabled = !trim.enabled;
        let trim = *trim;
        self.apply_skips();
        self.call("save the trim-silence setting", move |api| async move {
            api.set_silence_trim(podcast_id, trim).await
        });
    }

    fn skip_plan(&self) -> SkipPlan {
        let Some(current) = self.current.as_ref() else {
            return SkipPlan::default();
        };
        let total = self.state.borrow().total_duration;
        let outro = Duration::from_secs(current.details.end_skip.max(0) as u64);
        let end_at = (!outro.is_zero() && total > outro).then(|| total - outro);
        let trim = current.trim.is_some_and(|t| t.enabled);
        SkipPlan::new(&current.segments, trim, end_at)
    }

    /// Hands the current skip plan to the engine and shows it in the state.
    fn apply_skips(&mut self) {
        let plan = self.skip_plan();
        let trim = self
            .current
            .as_ref()
            .and_then(|c| c.trim)
            .map(|t| t.enabled);
        self.state.send_modify(|s| {
            s.skips.trim_silence = trim;
            s.skips.ads = plan.count(SkipKind::Ad);
            s.skips.silences = plan.count(SkipKind::Silence);
        });
        if self.current.as_ref().is_some_and(|c| c.started) {
            self.engine.set_skips(plan);
        }
    }

    /// Saves the current position if an episode is in progress.
    fn checkpoint(&mut self) {
        if let Some(save) = self.checkpoint_save() {
            self.sync(save);
        }
    }

    fn checkpoint_save(&mut self) -> Option<Save> {
        if self.state.borrow().live {
            return None;
        }
        let current = self.current.as_ref().filter(|c| c.started)?;
        let position = self
            .engine_position(current.track)
            .unwrap_or_else(|| self.position());
        self.tracker.on_checkpoint(position)
    }

    async fn shutdown(&mut self) {
        self.checkpoint();
        // Anything not sent in time is on disk and goes at the next start.
        match tokio::time::timeout(SHUTDOWN_SYNC_TIMEOUT, self.outbox.flush()).await {
            Ok(outbox::Flushed::Done) => tracing::debug!("saved progress on quit"),
            Ok(outbox::Flushed::Stopped(why)) => {
                tracing::info!("progress waits for the next start: {why}")
            }
            Err(_) => tracing::info!("progress waits for the next start: no answer in time"),
        }
        self.cancel_loading();
    }

    fn sync(&mut self, save: Save) {
        let Some(key) = self.current.as_ref().map(|c| c.episode.key()) else {
            return;
        };
        self.remember(key, Duration::from_secs_f64(save.position), false);
        tracing::debug!(secs = save.position, "saving position");
        if let Some(local) = &self.local {
            local.position_saved(key, save.position);
        }
        let total = self.state.borrow().total_duration;
        self.outbox.push(Change::Progress(outbox::Progress {
            episode: key,
            position: save.position,
            listened: save.listened,
            duration: (!total.is_zero()).then_some(total.as_secs_f64()),
            finished: false,
            downloaded: self.is_local(key),
        }));
    }

    fn is_local(&self, key: EpisodeKey) -> bool {
        self.local
            .as_ref()
            .is_some_and(|l| l.local_file(key).is_some())
    }

    /// Runs an API call in the background, logging a failure at `warn` so a broken
    /// sync is visible rather than silently lost.
    fn call<F, Fut>(&self, what: &'static str, f: F)
    where
        F: FnOnce(Arc<dyn PinepodsApi>) -> Fut,
        Fut: Future<Output = ApiResult<()>> + Send + 'static,
    {
        let fut = f(self.api.clone());
        tokio::spawn(async move {
            match fut.await {
                Ok(()) => tracing::debug!("{what}: done"),
                Err(err) => tracing::warn!("couldn't {what}: {err}"),
            }
        });
    }

    fn position(&self) -> Duration {
        self.state.borrow().current_position
    }

    fn engine_position(&self, track: TrackId) -> Option<Duration> {
        if let Some((sought, target, at)) = self.sought
            && sought == track
            && at.elapsed() < SEEK_SETTLES
        {
            return Some(target);
        }
        let status = self.engine.status();
        (status.track == Some(track)).then_some(status.position)
    }
}

/// The first episode of the queue as last seen that's on this computer, skipping
/// `finished` and those already played.
fn next_local(local: &dyn LocalAudio, outbox: &Outbox, finished: EpisodeKey) -> Option<Episode> {
    let mut queue = local.last_queue().filter(|q| q.carry_on)?;
    outbox.apply_to_queue(&mut queue.order);
    let mut rest = queue.order.into_iter().filter(|key| *key != finished);
    rest.find_map(|key| local.unplayed(key))
}

/// Whether the account plays the queue's next episode by itself.
async fn queue_carries_on(api: &dyn PinepodsApi) -> Result<bool, ApiError> {
    match api.http().get_auto_play_queue().await {
        Err(err) if err.is_transient() => Err(err),
        Err(err) => {
            // Servers without the setting always carry on.
            tracing::debug!("couldn't get the queue's auto-play setting: {err}");
            Ok(true)
        }
        on => on,
    }
}

/// The episode after `finished`, and the playlist it carries on, if any. An error when
/// the server couldn't be asked.
async fn what_plays_next(
    api: &dyn PinepodsApi,
    finished: EpisodeKey,
    podcast: Option<i64>,
    playlist: Option<i64>,
) -> Result<Option<(Episode, Option<i64>)>, ApiError> {
    if let Some(playlist_id) = playlist {
        match api.get_next_playlist_episode(finished, playlist_id).await {
            Ok(Some(episode)) => return Ok(Some((episode, playlist))),
            Ok(None) => tracing::info!("reached the end of the playlist"),
            Err(err) if err.is_transient() => return Err(err),
            Err(err) => tracing::warn!("couldn't get the playlist's next episode: {err}"),
        }
    }
    if let Some(podcast_id) = podcast.filter(|_| !finished.is_youtube)
        && match api.http().auto_play_next(podcast_id).await {
            Err(err) if err.is_transient() => return Err(err),
            Err(err) => {
                tracing::debug!("couldn't tell whether the podcast carries on: {err}");
                false
            }
            Ok(on) => on,
        }
    {
        match api.get_podcast_episodes(podcast_id).await {
            Ok(episodes) => {
                if let Some(episode) = next_newer(episodes, finished) {
                    return Ok(Some((episode, None)));
                }
            }
            Err(err) if err.is_transient() => return Err(err),
            Err(err) => tracing::warn!("couldn't get the podcast's next episode: {err}"),
        }
    }
    if !queue_carries_on(api).await? {
        return Ok(None);
    }
    let queue = api.get_queue().await?;
    Ok(next_in_queue(queue, finished).map(|e| (e, None)))
}

/// The next unfinished episode of a podcast released after `finished`.
fn next_newer(mut episodes: Vec<Episode>, finished: EpisodeKey) -> Option<Episode> {
    episodes.sort_by(|a, b| {
        (&a.episode_pub_date, a.episode_id).cmp(&(&b.episode_pub_date, b.episode_id))
    });
    let at = episodes.iter().position(|e| e.key() == finished)?;
    episodes
        .into_iter()
        .skip(at + 1)
        .find(|e| !e.completed && !e.hidden)
}

/// Where to start an episode: its saved position, unless it's finished or nearly so.
fn resume_position(episode: &Episode) -> Duration {
    let saved = Duration::from_secs(episode.listen_duration.unwrap_or(0).max(0) as u64);
    let total = Duration::from_secs(episode.episode_duration.max(0) as u64);
    let near_end = !total.is_zero() && saved + RESTART_THRESHOLD >= total;
    if episode.completed || near_end {
        Duration::ZERO
    } else {
        saved
    }
}

/// Where to fetch an episode's audio, by the mobile app's rule: the server's copy
/// when it has one (always for YouTube, whose feed URL is a web page, and for local
/// podcasts), otherwise
/// the original feed URL.
pub fn playback_url(api: &dyn PinepodsApi, episode: &Episode) -> String {
    let on_server = episode.downloaded || episode.episode_url.starts_with("local://");
    if episode.is_youtube || on_server {
        api.stream_url(episode.key())
    } else {
        episode.episode_url.clone()
    }
}

/// The queue entry to play after `finished`: the first by position that isn't the
/// episode that just ended or already played.
fn next_in_queue(queue: Vec<QueueItem>, finished: EpisodeKey) -> Option<Episode> {
    queue
        .into_iter()
        .filter(|item| item.key() != finished && !item.completed)
        .min_by_key(|item| item.queue_position.unwrap_or(i64::MAX))
        .map(|item| item.episode)
}

#[cfg(test)]
mod controller_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn episode(listen: Option<i64>, duration: i64, completed: bool) -> Episode {
        Episode {
            episode_id: 1,
            listen_duration: listen,
            episode_duration: duration,
            completed,
            ..Default::default()
        }
    }

    #[test]
    fn resumes_from_the_saved_position() {
        assert_eq!(
            resume_position(&episode(Some(600), 3600, false)),
            Duration::from_secs(600)
        );
    }

    #[test]
    fn starts_over_when_finished_or_nearly_so() {
        assert_eq!(
            resume_position(&episode(Some(600), 3600, true)),
            Duration::ZERO
        );
        assert_eq!(
            resume_position(&episode(Some(3590), 3600, false)),
            Duration::ZERO
        );
    }

    #[test]
    fn unknown_duration_still_resumes() {
        assert_eq!(
            resume_position(&episode(Some(42), 0, false)),
            Duration::from_secs(42)
        );
        assert_eq!(resume_position(&episode(None, 0, false)), Duration::ZERO);
    }

    fn queued(id: i64, position: Option<i64>, completed: bool) -> QueueItem {
        QueueItem {
            episode: Episode {
                episode_id: id,
                completed,
                ..Default::default()
            },
            queue_position: position,
            queue_date: None,
        }
    }

    fn key(id: i64) -> EpisodeKey {
        EpisodeKey {
            episode_id: id,
            is_youtube: false,
        }
    }

    #[test]
    fn next_in_queue_skips_the_finished_and_played_episodes() {
        let queue = vec![
            queued(1, Some(1), false),
            queued(2, Some(2), true),
            queued(4, Some(4), false),
            queued(3, Some(3), false),
        ];
        assert_eq!(next_in_queue(queue, key(1)).map(|e| e.episode_id), Some(3));
    }

    #[test]
    fn next_in_queue_puts_unpositioned_items_last_and_can_be_empty() {
        let queue = vec![queued(5, None, false), queued(6, Some(9), false)];
        assert_eq!(next_in_queue(queue, key(1)).map(|e| e.episode_id), Some(6));
        assert!(next_in_queue(vec![queued(1, Some(1), false)], key(1)).is_none());
    }

    #[test]
    fn next_in_queue_tells_youtube_and_podcast_ids_apart() {
        let mut video = queued(1, Some(1), false);
        video.episode.is_youtube = true;
        let next = next_in_queue(vec![video], key(1)).unwrap();
        assert!(next.is_youtube);
    }

    #[test]
    fn a_podcast_carries_on_with_its_next_newer_episode() {
        let episode = |id, date: &str, completed, hidden| Episode {
            episode_id: id,
            episode_pub_date: date.into(),
            completed,
            hidden,
            ..Default::default()
        };
        // As the server sends them: newest first.
        let list = || {
            vec![
                episode(5, "2026-05-05", false, false),
                episode(4, "2026-04-04", false, true),
                episode(3, "2026-03-03", true, false),
                episode(2, "2026-02-02", true, false),
                episode(1, "2026-01-01", false, false),
            ]
        };
        assert_eq!(next_newer(list(), key(2)).unwrap().episode_id, 5);
        assert!(next_newer(list(), key(5)).is_none());
        assert!(next_newer(list(), key(99)).is_none());
    }

    #[test]
    fn playback_url_follows_the_mobile_rule() {
        let client = crate::api::http::build_client().unwrap();
        let api = crate::api::HttpApi::new(client, "https://pods.example.com", "k&y".into(), 2);
        let mut ep = Episode {
            episode_id: 7,
            episode_url: "https://feeds.example.com/ep7.mp3".into(),
            ..Default::default()
        };
        assert_eq!(playback_url(&api, &ep), "https://feeds.example.com/ep7.mp3");

        ep.downloaded = true;
        assert_eq!(
            playback_url(&api, &ep),
            "https://pods.example.com/api/data/stream/7?api_key=k%26y&user_id=2"
        );

        ep.downloaded = false;
        ep.is_youtube = true;
        assert_eq!(
            playback_url(&api, &ep),
            "https://pods.example.com/api/data/stream/7?api_key=k%26y&user_id=2&type=youtube"
        );

        ep.is_youtube = false;
        ep.episode_url = "local:///opt/pinepods/local-media/tales/1.mp3".into();
        assert_eq!(
            playback_url(&api, &ep),
            "https://pods.example.com/api/data/stream/7?api_key=k%26y&user_id=2"
        );
    }
}
