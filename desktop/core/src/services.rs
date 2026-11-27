//! Everything a signed-in client runs under its UI: the API client, the player, the
//! system media controls and the now-playing socket.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};

use crate::api::http::{build_client, build_media_client};
use crate::api::{HttpApi, PinepodsApi};
use crate::art::Artwork;
use crate::auth::AuthState;
use crate::mediakeys;
use crate::nowplaying::{self, NowPlaying};
use crate::playback::{Playback, PlaybackConfig};

/// How to start the services. Clients keep their own settings and pass them in.
#[derive(Debug, Clone)]
pub struct ServicesConfig {
    /// Output device name; `None` for the system default.
    pub audio_device: Option<String>,
    pub volume: f32,
    pub media_keys: bool,
    pub skip_interval: Duration,
    /// Shown to other devices in the now-playing list; `None` for `<client> · <host>`.
    pub device_name: Option<String>,
}

impl Default for ServicesConfig {
    fn default() -> Self {
        Self {
            audio_device: None,
            volume: 1.0,
            media_keys: true,
            skip_interval: Duration::from_secs(15),
            device_name: None,
        }
    }
}

pub struct Services {
    pub api: Arc<dyn PinepodsApi>,
    pub playback: Playback,
    pub remote: NowPlaying,
    pub artwork: Artwork,
}

impl Services {
    /// Opens the audio device and starts the background tasks. Must be called inside
    /// a Tokio runtime.
    pub fn start(auth: &AuthState, config: ServicesConfig) -> Result<Self> {
        let api: Arc<dyn PinepodsApi> = Arc::new(HttpApi::new(
            build_client()?,
            &auth.server_name,
            auth.api_key.clone(),
            i64::from(auth.user_details.UserID),
        ));
        let playback = Playback::start(
            api.clone(),
            build_media_client()?,
            PlaybackConfig {
                device: config.audio_device,
                volume: config.volume,
            },
        )
        .context("couldn't start audio")?;
        let artwork = Artwork::new(build_client()?, &auth.server_name);
        if config.media_keys {
            mediakeys::start(
                playback.clone(),
                mediakeys::Config {
                    skip: config.skip_interval,
                    artwork: Some(artwork.clone()),
                },
            );
        }
        let remote = NowPlaying::start(
            nowplaying::Config {
                server: auth.server_name.clone(),
                api_key: auth.api_key.clone(),
                user_id: i64::from(auth.user_details.UserID),
                device_name: config.device_name,
            },
            api.clone(),
            playback.clone(),
        );
        Ok(Self {
            api,
            playback,
            remote,
            artwork,
        })
    }

    /// Saves the position and closes the socket so other devices drop this one now.
    pub async fn shutdown(&self) {
        tokio::join!(self.remote.shutdown(), self.playback.shutdown());
    }
}
