//! Everything a signed-in client runs under its UI: the API client, the player, the
//! system media controls and the now-playing socket.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};

use crate::api::http::{build_client, build_media_client};
use crate::api::{HttpApi, PinepodsApi};
use crate::art::Artwork;
use crate::auth::AuthState;
use crate::downloads::{self, Downloads};
use crate::mediakeys;
use crate::net::{self, Connection, Presence};
use crate::nowplaying::{self, NowPlaying};
use crate::outbox::{ApiSink, Outbox};
use crate::playback::{self as playback, LocalAudio, Playback, PlaybackConfig};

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
    /// Whether the server answered at sign-in. Pretending it's away also keeps changes
    /// back.
    pub server: net::presence::Start,
}

impl Default for ServicesConfig {
    fn default() -> Self {
        Self {
            audio_device: None,
            volume: 1.0,
            media_keys: true,
            skip_interval: Duration::from_secs(15),
            device_name: None,
            server: net::presence::Start::Reached,
        }
    }
}

pub struct Services {
    pub api: Arc<dyn PinepodsApi>,
    pub playback: Playback,
    pub remote: NowPlaying,
    pub artwork: Artwork,
    /// Episodes downloaded to this computer.
    pub downloads: Downloads,
    /// Changes waiting for the server.
    pub outbox: Outbox,
    /// Whether the server can be reached.
    pub presence: Presence,
    /// Keeps the second server address recognizable, and watches the server.
    upkeep: [tokio::task::JoinHandle<()>; 2],
}

impl Services {
    /// Opens the audio device and starts the background tasks. Must be called inside
    /// a Tokio runtime.
    pub fn start(auth: &AuthState, config: ServicesConfig) -> Result<Self> {
        let http = HttpApi::new(
            build_client()?,
            &auth.server_name,
            auth.api_key.clone(),
            i64::from(auth.user_details.UserID),
        );
        let upkeep = tokio::spawn(net::link::maintain(Connection::global(), http.clone()));
        let api: Arc<dyn PinepodsApi> = Arc::new(http.clone());
        let user_id = i64::from(auth.user_details.UserID);
        let downloads_dir = downloads::account_dir(&auth.server_name, user_id)
            .context("couldn't find a folder for downloads")?;
        let artwork = Artwork::with_saved(
            build_client()?,
            &auth.server_name,
            Some(downloads_dir.join(downloads::index::ART_DIR)),
        );
        let outbox = Outbox::open(
            Arc::new(ApiSink::new(api.clone())),
            Some(downloads_dir.join(crate::outbox::FILE)),
        );
        outbox.hold(config.server == net::presence::Start::Pretend);
        outbox.run();
        let presence = Presence::new(http, outbox.clone(), config.server);
        let watch = tokio::spawn(presence.clone().watch(Connection::global()));
        let url_api = api.clone();
        let downloads = Downloads::start(
            downloads_dir,
            build_media_client()?,
            Arc::new(move |episode| playback::playback_url(url_api.as_ref(), episode)),
            Some(artwork.clone()),
        )
        .context("couldn't open the downloads folder")?;
        let playback = Playback::start(
            api.clone(),
            build_media_client()?,
            PlaybackConfig {
                device: config.audio_device,
                volume: config.volume,
            },
            Some(Arc::new(downloads.clone()) as Arc<dyn LocalAudio>),
            outbox.clone(),
        )
        .context("couldn't start audio")?;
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
            downloads,
            outbox,
            presence,
            upkeep: [upkeep, watch],
        })
    }

    /// Saves the position and closes the socket so other devices drop this one now.
    pub async fn shutdown(&self) {
        tokio::join!(self.remote.shutdown(), self.playback.shutdown());
        self.downloads.stop();
        self.downloads.flush();
        self.upkeep.iter().for_each(|task| task.abort());
    }
}
