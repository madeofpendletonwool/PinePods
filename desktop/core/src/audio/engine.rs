//! The audio output thread.
//!
//! rodio's device sink isn't `Send` on macOS, so a dedicated thread owns it along with
//! the [`Player`]. Everyone else talks to it through [`AudioEngine`], a cheap
//! `Send + Sync` handle. Decoding happens on each [`Track`]'s own thread, so nothing
//! here ever waits on the network.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Weak};
use std::thread;
use std::time::Duration;

use rodio::cpal::ErrorKind;
use rodio::cpal::traits::{DeviceTrait, HostTrait};
use rodio::mixer::Mixer;
use rodio::{ChannelCount, DeviceSinkBuilder, MixerDeviceSink, Player, SampleRate};
use thiserror::Error;
use tokio::sync::{mpsc, watch};

use super::media::Media;
use super::skip::{SkipPlan, SkipRange};
use super::track::{Track, TrackEvent, TrackOptions};

/// How often the thread samples the playback position and checks for the end.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("couldn't open the audio device: {0}")]
    Device(#[from] rodio::DeviceSinkError),
    #[error("the audio thread stopped")]
    ThreadGone,
}

/// Identifies one loaded track, so events about a track that has since been replaced
/// can be told apart and ignored.
pub type TrackId = u64;

enum Command {
    Load {
        track: TrackId,
        media: Media,
        start: Duration,
        paused: bool,
        speed: f32,
        skips: SkipPlan,
    },
    /// From the decoder thread: the format is known, so output can start.
    Ready {
        track: TrackId,
        channels: ChannelCount,
        sample_rate: SampleRate,
        duration: Option<Duration>,
        live: bool,
    },
    Play,
    Pause,
    Stop,
    Seek(Duration),
    SetSpeed(f32),
    SetSkips(SkipPlan),
    SetVolume(f32),
}

#[derive(Debug, Clone, PartialEq)]
pub enum EngineEvent {
    /// It's decoding and a device plays it. `duration` comes from the file when the format records it.
    Loaded {
        track: TrackId,
        duration: Option<Duration>,
        live: bool,
    },
    Finished {
        track: TrackId,
    },
    /// Opening or reading the audio failed. `position` is where reading stopped;
    /// `retryable` is false when the data itself is bad.
    Failed {
        track: TrackId,
        message: String,
        position: Duration,
        retryable: bool,
    },
    SeekFailed {
        track: TrackId,
        message: String,
    },
    Skipped {
        track: TrackId,
        range: SkipRange,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct EngineStatus {
    pub track: Option<TrackId>,
    pub paused: bool,
    pub position: Duration,
    /// Waiting on the network: the device is playing silence.
    pub buffering: bool,
}

#[derive(Clone)]
pub struct AudioEngine {
    commands: std_mpsc::Sender<Command>,
    status: watch::Receiver<EngineStatus>,
    /// The thread exits once every handle is gone. Decoder threads hold senders too,
    /// so a closed channel alone can't signal that.
    _alive: Arc<()>,
}

impl AudioEngine {
    /// Opens the output device on a new thread. `device` is a name from
    /// [`output_device_names`]; `None` or an unknown name uses the system default.
    /// Without a working device it tries again when there's something to play.
    pub fn spawn(
        device: Option<String>,
        volume: f32,
        events: mpsc::UnboundedSender<EngineEvent>,
    ) -> Result<Self, EngineError> {
        let (commands, rx) = std_mpsc::channel();
        let (status_tx, status) = watch::channel(EngineStatus::default());

        let self_tx = commands.clone();
        let alive = Arc::new(());
        let handles = Arc::downgrade(&alive);
        thread::Builder::new()
            .name(format!("{}-audio", crate::identity::get().slug))
            .spawn(move || {
                let lost = Arc::new(AtomicBool::new(false));
                let sink = open_sink(device.as_deref(), &lost)
                    .inspect_err(|e| tracing::warn!("no sound for now: {e}"))
                    .ok();
                EngineThread {
                    sink,
                    device,
                    lost,
                    current: None,
                    volume,
                    status: status_tx,
                    events,
                    commands: self_tx,
                    handles,
                }
                .run(rx);
            })
            .map_err(|_| EngineError::ThreadGone)?;

        Ok(Self {
            commands,
            status,
            _alive: alive,
        })
    }

    pub fn status(&self) -> EngineStatus {
        *self.status.borrow()
    }

    pub fn load(
        &self,
        track: TrackId,
        media: Media,
        start: Duration,
        paused: bool,
        speed: f32,
        skips: SkipPlan,
    ) {
        self.send(Command::Load {
            track,
            media,
            start,
            paused,
            speed,
            skips,
        });
    }

    pub fn play(&self) {
        self.send(Command::Play);
    }

    pub fn pause(&self) {
        self.send(Command::Pause);
    }

    pub fn stop(&self) {
        self.send(Command::Stop);
    }

    pub fn seek(&self, position: Duration) {
        self.send(Command::Seek(position));
    }

    pub fn set_speed(&self, speed: f32) {
        self.send(Command::SetSpeed(speed));
    }

    pub fn set_skips(&self, skips: SkipPlan) {
        self.send(Command::SetSkips(skips));
    }

    pub fn set_volume(&self, volume: f32) {
        self.send(Command::SetVolume(volume.clamp(0.0, 1.0)));
    }

    fn send(&self, command: Command) {
        if self.commands.send(command).is_err() {
            tracing::error!("audio thread has exited; dropping command");
        }
    }
}

/// Names of the output devices, for the settings page.
pub fn output_device_names() -> Vec<String> {
    let host = rodio::cpal::default_host();
    let Ok(devices) = host.output_devices() else {
        return Vec::new();
    };
    devices
        .filter_map(|d| d.description().ok().map(|desc| desc.name().to_string()))
        .collect()
}

/// An open output device, and the mixer it plays.
struct Sink {
    mixer: Mixer,
    _device: Option<MixerDeviceSink>,
}

/// `lost` is set when the device goes away or the system switches to another.
fn open_sink(device: Option<&str>, lost: &Arc<AtomicBool>) -> Result<Sink, EngineError> {
    lost.store(false, Ordering::Relaxed);
    #[cfg(test)]
    if let Some(sink) = device.and_then(test_device::open) {
        return sink;
    }
    let on_error = || {
        let lost = lost.clone();
        move |err: rodio::cpal::Error| {
            if matches!(
                err.kind(),
                ErrorKind::DeviceNotAvailable
                    | ErrorKind::StreamInvalidated
                    | ErrorKind::HostUnavailable
            ) {
                lost.store(true, Ordering::Relaxed);
            }
            tracing::debug!("audio device: {err}");
        }
    };
    let named = device.filter(|name| *name != "default").and_then(|name| {
        let found = rodio::cpal::default_host()
            .output_devices()
            .ok()?
            .find(|d| {
                d.description()
                    .map(|desc| desc.name() == name)
                    .unwrap_or(false)
            });
        if found.is_none() {
            tracing::warn!(device = name, "audio device not found; using the default");
        }
        found
    });
    let device = match named {
        Some(device) => device,
        None => rodio::cpal::default_host()
            .default_output_device()
            .ok_or(rodio::DeviceSinkError::NoDevice)?,
    };
    // rodio asks for a fixed ~50 ms buffer, which some devices refuse (Bluetooth
    // headphones on macOS, for one). Their own default size works everywhere.
    let mut sink = match DeviceSinkBuilder::from_device(device.clone())?
        .with_error_callback(on_error())
        .open_stream()
    {
        Ok(sink) => sink,
        Err(err) => {
            tracing::info!("audio device refused rodio's buffer size ({err}); using its default");
            DeviceSinkBuilder::from_device(device)?
                .with_error_callback(on_error())
                .with_buffer_size(rodio::cpal::BufferSize::Default)
                .open_stream()?
        }
    };
    // rodio prints to stderr when the sink drops, which would land on the TUI.
    sink.log_on_drop(false);
    Ok(Sink {
        mixer: sink.mixer().clone(),
        _device: Some(sink),
    })
}

/// Devices for tests: they make no sound and need no hardware.
#[cfg(test)]
pub(crate) mod test_device {
    use super::{EngineError, Sink};
    use rodio::{ChannelCount, SampleRate};
    use std::time::Duration;

    /// Plays 20 times faster than a real one.
    pub const FAST: &str = "test: fast";
    /// Never opens.
    pub const MISSING: &str = "test: missing";

    pub(super) fn open(name: &str) -> Option<Result<Sink, EngineError>> {
        match name {
            MISSING => return Some(Err(rodio::DeviceSinkError::NoDevice.into())),
            FAST => {}
            _ => return None,
        }
        let (channels, rate) = (ChannelCount::MIN, SampleRate::new(8_000).unwrap());
        let (mixer, mut output) = rodio::mixer::mixer(channels, rate);
        std::thread::spawn(move || {
            loop {
                for _ in 0..320 {
                    let _ = output.next();
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        });
        Some(Ok(Sink {
            mixer,
            _device: None,
        }))
    }
}

struct Current {
    id: TrackId,
    track: Track,
    /// Created once the decoder knows the format.
    player: Option<Player>,
    format: Option<(ChannelCount, SampleRate)>,
    paused: bool,
}

struct EngineThread {
    /// `None` while there's no device to play on.
    sink: Option<Sink>,
    device: Option<String>,
    lost: Arc<AtomicBool>,
    current: Option<Current>,
    volume: f32,
    status: watch::Sender<EngineStatus>,
    events: mpsc::UnboundedSender<EngineEvent>,
    /// Handed to decoder threads so they can report back here.
    commands: std_mpsc::Sender<Command>,
    handles: Weak<()>,
}

impl EngineThread {
    fn run(mut self, commands: std_mpsc::Receiver<Command>) {
        loop {
            match commands.recv_timeout(POLL_INTERVAL) {
                Ok(command) => self.handle(command),
                Err(std_mpsc::RecvTimeoutError::Timeout) => {}
                Err(std_mpsc::RecvTimeoutError::Disconnected) => break,
            }
            if self.handles.strong_count() == 0 {
                break;
            }
            self.poll();
        }
        self.stop();
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::Load {
                track,
                media,
                start,
                paused,
                speed,
                skips,
            } => self.load(track, media, start, paused, speed, skips),
            Command::Ready {
                track,
                channels,
                sample_rate,
                duration,
                live,
            } => {
                if self.start_output(track, channels, sample_rate) {
                    let _ = self.events.send(EngineEvent::Loaded {
                        track,
                        duration,
                        live,
                    });
                }
            }
            Command::Play => self.set_paused(false),
            Command::Pause => self.set_paused(true),
            Command::Stop => self.stop(),
            Command::Seek(position) => {
                if let Some(current) = &self.current {
                    current.track.seek(position);
                }
            }
            Command::SetSpeed(speed) => {
                if let Some(current) = &self.current {
                    current.track.set_speed(speed);
                }
            }
            Command::SetSkips(skips) => {
                if let Some(current) = &self.current {
                    current.track.set_skips(skips);
                }
            }
            Command::SetVolume(volume) => {
                self.volume = volume;
                if let Some(player) = self.current.as_ref().and_then(|c| c.player.as_ref()) {
                    player.set_volume(volume);
                }
            }
        }
    }

    fn load(
        &mut self,
        id: TrackId,
        media: Media,
        start: Duration,
        paused: bool,
        speed: f32,
        skips: SkipPlan,
    ) {
        self.stop();
        let commands = self.commands.clone();
        let events = self.events.clone();
        let track = Track::spawn(
            media,
            TrackOptions {
                start,
                speed,
                skips,
            },
            move |event| {
                let event = match event {
                    TrackEvent::Ready {
                        channels,
                        sample_rate,
                        duration,
                        live,
                    } => {
                        let _ = commands.send(Command::Ready {
                            track: id,
                            channels,
                            sample_rate,
                            duration,
                            live,
                        });
                        return;
                    }
                    TrackEvent::SeekFailed { message } => {
                        EngineEvent::SeekFailed { track: id, message }
                    }
                    TrackEvent::Failed {
                        message,
                        position,
                        retryable,
                    } => EngineEvent::Failed {
                        track: id,
                        message,
                        position,
                        retryable,
                    },
                };
                let _ = events.send(event);
            },
        );
        self.current = Some(Current {
            id,
            track,
            player: None,
            format: None,
            paused,
        });
    }

    /// Returns whether the track is playing on a device.
    fn start_output(
        &mut self,
        id: TrackId,
        channels: ChannelCount,
        sample_rate: SampleRate,
    ) -> bool {
        let Some(current) = self.current.as_mut().filter(|c| c.id == id) else {
            return false;
        };
        current.format = Some((channels, sample_rate));
        if self.sink.is_none() {
            match open_sink(self.device.as_deref(), &self.lost) {
                Ok(sink) => self.sink = Some(sink),
                Err(err) => {
                    let _ = self.events.send(EngineEvent::Failed {
                        track: id,
                        message: err.to_string(),
                        position: current.track.position(),
                        retryable: true,
                    });
                    return false;
                }
            }
        }
        let Some(sink) = &self.sink else {
            return false;
        };
        let player = Player::connect_new(&sink.mixer);
        player.set_volume(self.volume);
        if current.paused {
            player.pause();
        }
        player.append(current.track.source(channels, sample_rate));
        current.player = Some(player);
        true
    }

    fn set_paused(&mut self, paused: bool) {
        let Some(current) = self.current.as_mut() else {
            return;
        };
        current.paused = paused;
        if let Some(player) = &current.player {
            if paused {
                player.pause();
            } else {
                player.play();
            }
        }
    }

    fn stop(&mut self) {
        if let Some(current) = self.current.take()
            && let Some(player) = current.player
        {
            player.stop();
        }
    }

    /// Moves what's playing to the device the system has now.
    fn reopen(&mut self) {
        tracing::info!("the audio device changed");
        self.sink = None;
        self.lost.store(false, Ordering::Relaxed);
        let Some(current) = self.current.as_mut() else {
            return;
        };
        current.player = None;
        if let Some((channels, sample_rate)) = current.format {
            let id = current.id;
            self.start_output(id, channels, sample_rate);
        }
    }

    fn poll(&mut self) {
        if self.lost.load(Ordering::Relaxed) {
            self.reopen();
        }
        let status = match &self.current {
            Some(current) if current.player.is_some() && current.track.drained() => {
                let id = current.id;
                self.stop();
                let _ = self.events.send(EngineEvent::Finished { track: id });
                EngineStatus::default()
            }
            Some(current) => {
                if let Some(range) = current.track.take_played_skip() {
                    let _ = self.events.send(EngineEvent::Skipped {
                        track: current.id,
                        range,
                    });
                }
                EngineStatus {
                    track: Some(current.id),
                    paused: current.paused,
                    position: current.track.position(),
                    buffering: !current.paused && current.track.starved(),
                }
            }
            None => EngineStatus::default(),
        };
        self.status.send_if_modified(|current| {
            let changed = *current != status;
            *current = status;
            changed
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Computers without a sound device, such as build servers, still open the app.
    #[test]
    fn starts_with_or_without_a_device() {
        let (events, _rx) = mpsc::unbounded_channel();
        let engine = AudioEngine::spawn(Some("no such device".into()), 0.0, events).unwrap();
        engine.set_volume(0.5);
        assert_eq!(engine.status(), EngineStatus::default());
    }
}
