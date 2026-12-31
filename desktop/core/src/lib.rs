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

/// Seconds from a feed, a server or another device. Nonsense becomes the nearest
/// sensible time: `Duration` panics on what it can't hold.
pub fn seconds(value: f64) -> std::time::Duration {
    const MOST: f64 = 1e9;
    let value = if value.is_nan() { 0.0 } else { value };
    std::time::Duration::from_secs_f64(value.clamp(0.0, MOST))
}

#[cfg(test)]
#[test]
fn seconds_takes_anything() {
    use std::time::Duration;
    assert_eq!(seconds(1.5), Duration::from_millis(1500));
    assert_eq!(seconds(-3.0), Duration::ZERO);
    assert_eq!(seconds(f64::NAN), Duration::ZERO);
    assert!(seconds(1e300) + seconds(f64::INFINITY) > Duration::from_secs(1));
}
