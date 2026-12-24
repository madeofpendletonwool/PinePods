//! Everything a PinePods client needs below its UI: the API client, sign-in and the
//! saved session, cover art, the audio engine and player, system media controls,
//! the cross-device now-playing socket and updating the desktop app.
//!
//! Started from Firewood (the terminal client), which runs on the same code.

pub mod api;
pub mod art;
pub mod audio;
pub mod auth;
pub mod downloads;
pub mod identity;
pub mod mediakeys;
pub mod net;
pub mod nowplaying;
pub mod opml;
pub mod outbox;
pub mod paths;
pub mod playback;
pub mod services;
pub mod theme;
pub mod transcript;
pub mod update;
pub mod video;
