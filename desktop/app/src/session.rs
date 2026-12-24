//! The signed-in account and the services running for it.

use std::sync::Arc;

use gpui_kit::{App, AppContext as _, Global};
use pinepods_core::api::Api;
use pinepods_core::auth::{AuthState, SessionStorage};
use pinepods_core::net::{self, Connection};
use pinepods_core::playback::Playback;
use pinepods_core::services::{Services, ServicesConfig};

use crate::images::ArtClient;
use crate::runtime::{self, RUNTIME};
use crate::settings::Settings;

pub struct Session {
    pub auth: AuthState,
    pub services: Arc<Services>,
}

impl Global for Session {}

impl Session {
    pub fn api(&self) -> Api {
        self.services.api.clone()
    }

    pub fn playback(&self) -> &Playback {
        &self.services.playback
    }

    pub fn remote(&self) -> &pinepods_core::nowplaying::NowPlaying {
        &self.services.remote
    }

    pub fn display_name(&self) -> String {
        let user = &self.auth.user_details;
        user.Fullname
            .clone()
            .filter(|n| !n.trim().is_empty())
            .or_else(|| user.Username.clone())
            .unwrap_or_default()
    }

    pub fn server(&self) -> &str {
        &self.auth.server_name
    }
}

/// The art client GPUI's `img()` loads covers through.
pub struct Art(pub Arc<ArtClient>);

impl Global for Art {}

/// Starts the services for `auth` and makes it the current session.
pub fn start(auth: AuthState, cx: &mut App) -> anyhow::Result<()> {
    // An account given in the environment leaves nothing behind on this computer.
    let from_env = std::env::var_os("PINEPODS_SERVER").is_some()
        && std::env::var_os("PINEPODS_API_KEY").is_some();
    Connection::global().open(&auth.server_name, !from_env);
    let settings = cx.global::<Settings>();
    let config = ServicesConfig {
        volume: settings.volume,
        media_keys: settings.media_keys,
        skip_interval: settings.skip_forward(),
        // A pretend-offline start keeps changes back like a real one would.
        hold_changes: crate::offline::forced(),
        ..ServicesConfig::default()
    };
    let services = {
        let _guard = RUNTIME.enter();
        Services::start(&auth, config)?
    };
    cx.global::<Art>()
        .0
        .set_artwork(Some(services.artwork.clone()));
    cx.global::<Settings>().apply_skips();
    let downloads = services.downloads.clone();
    cx.set_global(Session {
        auth,
        services: Arc::new(services),
    });
    crate::downloads::init(downloads, cx);
    crate::platform::session_started(cx);
    Ok(())
}

/// Stops playback, forgets the saved login and drops the session.
pub fn sign_out(cx: &mut App) {
    if let Some(session) = cx.try_global::<Session>() {
        let services = session.services.clone();
        let server = session.auth.server_name.clone();
        cx.background_spawn(runtime::spawn(async move {
            services.shutdown().await;
            let connection = Connection::global();
            net::link::release(&connection, services.api.http()).await;
            connection.close(&server);
        }))
        .detach();
    }
    if let Err(e) = SessionStorage::clear_session() {
        tracing::warn!("couldn't clear the saved session: {e:#}");
    }
    cx.global::<Art>().0.set_artwork(None);
    crate::downloads::clear(cx);
    crate::offline::set(false, cx);
    cx.remove_global::<Session>();
    crate::platform::session_ended(cx);
}
