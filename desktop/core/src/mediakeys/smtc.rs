//! The system media transport controls on Windows: the media flyout, the lock
//! screen and the keyboard's media keys.
//!
//! The controls normally belong to a window. A `MediaPlayer` with its own commands
//! switched off lends its controls instead, so this thread needs no window and the
//! app's window can come and go.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Media::Playback::MediaPlayer;
use windows::Media::{
    MediaPlaybackStatus, MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs,
    SystemMediaTransportControls, SystemMediaTransportControlsButton as Button,
    SystemMediaTransportControlsButtonPressedEventArgs,
    SystemMediaTransportControlsTimelineProperties,
};
use windows::Storage::StorageFile;
use windows::Storage::Streams::RandomAccessStreamReference;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::core::{HSTRING, Ref, Result};

use super::{Control, Snapshot, Status, Update};

pub fn serve(
    controls: UnboundedSender<Control>,
    mut updates: UnboundedReceiver<Update>,
    _skip: Duration,
) {
    // SAFETY: this thread is ours; WinRT only needs initialising once on it.
    if let Err(e) = unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
        tracing::debug!("RoInitialize: {e}");
    }
    let mut smtc = match Smtc::open(controls) {
        Ok(smtc) => smtc,
        Err(e) => {
            tracing::warn!("media keys are off: couldn't open the media controls ({e})");
            return;
        }
    };
    tracing::info!("media keys: using the system media transport controls");
    let mut warned = false;
    while let Some(update) = updates.blocking_recv() {
        if !update.due() {
            continue;
        }
        if let Err(e) = smtc.show(&update.now) {
            if warned {
                tracing::debug!("couldn't update the media controls: {e}");
            } else {
                tracing::warn!("couldn't update the media controls: {e}");
                warned = true;
            }
        }
    }
}

struct Smtc {
    // Owns the controls; dropping it would take them away.
    _player: MediaPlayer,
    controls: SystemMediaTransportControls,
    /// The episode shown, so its details are only cleared when it changes.
    track: Option<String>,
    artwork: Option<PathBuf>,
}

impl Smtc {
    fn open(sender: UnboundedSender<Control>) -> Result<Self> {
        let player = MediaPlayer::new()?;
        // Its own play/pause handling would fight ours.
        player.CommandManager()?.SetIsEnabled(false)?;
        let controls = player.SystemMediaTransportControls()?;
        controls.SetIsEnabled(true)?;
        controls.SetIsPlayEnabled(true)?;
        controls.SetIsPauseEnabled(true)?;
        controls.SetIsStopEnabled(true)?;
        controls.SetIsNextEnabled(true)?;
        controls.SetIsPreviousEnabled(true)?;
        controls.SetIsFastForwardEnabled(true)?;
        controls.SetIsRewindEnabled(true)?;

        let buttons = sender.clone();
        controls.ButtonPressed(&TypedEventHandler::new(
            move |_, args: Ref<SystemMediaTransportControlsButtonPressedEventArgs>| {
                if let Some(control) = control_for(args.ok()?.Button()?) {
                    let _ = buttons.send(control);
                }
                Ok(())
            },
        ))?;
        controls.PlaybackPositionChangeRequested(&TypedEventHandler::new(
            move |_, args: Ref<PlaybackPositionChangeRequestedEventArgs>| {
                let at = args.ok()?.RequestedPlaybackPosition()?;
                if at.Duration >= 0 {
                    let _ = sender.send(Control::SetPosition(from_span(at)));
                }
                Ok(())
            },
        ))?;
        Ok(Self {
            _player: player,
            controls,
            track: None,
            artwork: None,
        })
    }

    fn show(&mut self, now: &Snapshot) -> Result<()> {
        let display = self.controls.DisplayUpdater()?;
        let Some(track) = &now.track else {
            if self.track.take().is_some() {
                self.artwork = None;
                display.ClearAll()?;
                display.Update()?;
            }
            return self
                .controls
                .SetPlaybackStatus(MediaPlaybackStatus::Stopped);
        };
        if self.track.as_deref() != Some(track.id.as_str()) {
            display.ClearAll()?;
            self.track = Some(track.id.clone());
            self.artwork = None;
        }
        display.SetType(MediaPlaybackType::Music)?;
        let music = display.MusicProperties()?;
        music.SetTitle(&HSTRING::from(track.title.as_str()))?;
        music.SetArtist(&HSTRING::from(track.podcast.as_str()))?;
        if let Some(file) = &track.artwork_file
            && self.artwork.as_ref() != Some(file)
        {
            match thumbnail(file) {
                Ok(image) => {
                    display.SetThumbnail(&image)?;
                    self.artwork = Some(file.clone());
                }
                Err(e) => tracing::debug!(
                    "couldn't load {} for the media controls: {e}",
                    file.display()
                ),
            }
        }
        display.Update()?;

        self.controls.SetPlaybackStatus(match now.status {
            Status::Playing => MediaPlaybackStatus::Playing,
            Status::Paused => MediaPlaybackStatus::Paused,
            Status::Stopped => MediaPlaybackStatus::Stopped,
        })?;
        self.controls.SetPlaybackRate(now.rate)?;
        let timeline = SystemMediaTransportControlsTimelineProperties::new()?;
        timeline.SetStartTime(span(Duration::ZERO))?;
        timeline.SetMinSeekTime(span(Duration::ZERO))?;
        timeline.SetEndTime(span(track.duration))?;
        timeline.SetMaxSeekTime(span(track.duration))?;
        timeline.SetPosition(span(now.position.min(track.duration)))?;
        self.controls.UpdateTimelineProperties(&timeline)
    }
}

fn control_for(button: Button) -> Option<Control> {
    Some(match button {
        Button::Play => Control::Play,
        Button::Pause => Control::Pause,
        Button::Stop => Control::Stop,
        Button::Next => Control::Next,
        Button::Previous => Control::Previous,
        Button::FastForward => Control::Forward(None),
        Button::Rewind => Control::Backward(None),
        _ => return None,
    })
}

fn thumbnail(file: &Path) -> Result<RandomAccessStreamReference> {
    let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(file.as_os_str()))?.join()?;
    RandomAccessStreamReference::CreateFromFile(&file)
}

/// A `TimeSpan` counts 100-nanosecond ticks.
fn span(duration: Duration) -> TimeSpan {
    TimeSpan {
        Duration: i64::try_from(duration.as_nanos() / 100).unwrap_or(i64::MAX),
    }
}

fn from_span(span: TimeSpan) -> Duration {
    Duration::from_nanos(
        u64::try_from(span.Duration)
            .unwrap_or(0)
            .saturating_mul(100),
    )
}
