//! Starting with the computer, in the tray.

use auto_launch::{AutoLaunch, AutoLaunchBuilder};

/// Given on the command line by the system at sign-in: start without a window.
pub const HIDDEN: &str = "--hidden";

pub fn starts_hidden() -> bool {
    std::env::args().any(|arg| arg == HIDDEN)
}

fn entry() -> anyhow::Result<AutoLaunch> {
    // An AppImage runs from a temporary mount; the file itself is in `APPIMAGE`.
    let path = match std::env::var_os("APPIMAGE") {
        Some(image) => image.into(),
        None => std::env::current_exe()?,
    };
    Ok(AutoLaunchBuilder::new()
        .set_app_name("PinePods Desktop")
        .set_app_path(&path.to_string_lossy())
        .set_bundle_identifiers(&[super::APP_ID])
        .set_args(&[HIDDEN])
        .build()?)
}

pub fn is_on() -> bool {
    entry()
        .and_then(|e| Ok(e.is_enabled()?))
        .unwrap_or_else(|e| {
            tracing::warn!("couldn't read whether PinePods starts at sign-in: {e:#}");
            false
        })
}

pub fn set(on: bool) -> anyhow::Result<()> {
    let entry = entry()?;
    if on {
        entry.enable()?;
    } else if entry.is_enabled()? {
        entry.disable()?;
    }
    Ok(())
}
