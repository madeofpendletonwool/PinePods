//! Who this client is: its name in the user agent, the device list and the system
//! media controls, and the folder its files live in. Set once at startup.

use std::sync::OnceLock;

#[derive(Debug, Clone, Copy)]
pub struct Identity {
    /// Shown to people: `PinePods`, `Firewood`.
    pub name: &'static str,
    /// Lowercase, for paths, the keychain, D-Bus names and thread names.
    pub slug: &'static str,
    /// The now-playing `device_type`; clients pick their icon from it.
    pub device_type: &'static str,
    pub version: &'static str,
}

static IDENTITY: OnceLock<Identity> = OnceLock::new();

const DEFAULT: Identity = Identity {
    name: "PinePods",
    slug: "pinepods-desktop",
    device_type: "Desktop",
    version: env!("CARGO_PKG_VERSION"),
};

/// Sets the identity. Only the first call counts.
pub fn set(identity: Identity) {
    let _ = IDENTITY.set(identity);
}

pub fn get() -> &'static Identity {
    IDENTITY.get().unwrap_or(&DEFAULT)
}

pub fn user_agent() -> String {
    let id = get();
    format!("{}/{}", id.name.replace(' ', ""), id.version)
}
