//! What is kept of the connection between launches. Addresses go in
//! `connection.json`; header values and the share link go in the credential store, or
//! in that file (readable by its owner only) when there is no credential store.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::{CustomHeader, ServerProof};
use crate::paths;

const FILE: &str = "connection.json";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Saved {
    pub server: String,
    pub alternate: Option<String>,
    pub prefer_alternate: bool,
    /// https addresses that passed the full check; their certificate vouches since.
    pub confirmed: BTreeSet<String>,
    /// Only without a credential store.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secrets: Option<Secrets>,
    /// There is something in the credential store, so it's worth asking.
    pub has_secrets: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Secrets {
    pub headers: Vec<CustomHeader>,
    pub proof: Option<ServerProof>,
}

impl Secrets {
    pub fn is_empty(&self) -> bool {
        self.headers.is_empty() && self.proof.is_none()
    }
}

fn entry(server: &str) -> keyring::Result<keyring::Entry> {
    keyring::Entry::new(crate::identity::get().slug, &format!("connection {server}"))
}

pub(super) fn load(server: &str) -> Option<(Saved, Secrets)> {
    let path = paths::config_dir().ok()?.join(FILE);
    let saved: Saved = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    if saved.server != server {
        return None;
    }
    let secrets = match &saved.secrets {
        Some(s) => s.clone(),
        None if saved.has_secrets => entry(server)
            .and_then(|e| e.get_password())
            .ok()
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default(),
        None => Secrets::default(),
    };
    Some((saved, secrets))
}

/// Saves both parts. The credential store is only touched when `secrets_changed`.
pub(super) fn save(mut saved: Saved, secrets: Secrets, secrets_changed: bool) {
    let Ok(dir) = paths::config_dir() else { return };
    let path = dir.join(FILE);
    if secrets_changed {
        saved.secrets = None;
        saved.has_secrets = !secrets.is_empty();
        if secrets.is_empty() {
            if let Ok(e) = entry(&saved.server) {
                let _ = e.delete_credential();
            }
        } else {
            let json = serde_json::to_string(&secrets).unwrap_or_default();
            if let Err(e) = entry(&saved.server).and_then(|entry| entry.set_password(&json)) {
                tracing::warn!(
                    "credential store unavailable ({e}); keeping headers in a private file"
                );
                saved.secrets = Some(secrets);
            }
        }
    } else if let Some((previous, _)) = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Saved>(&b).ok())
        .map(|p| (p, ()))
    {
        saved.secrets = previous.secrets;
        saved.has_secrets = previous.has_secrets;
    }
    if saved.alternate.is_none() && !saved.has_secrets {
        let _ = std::fs::remove_file(&path);
        return;
    }
    match serde_json::to_vec_pretty(&saved) {
        Ok(json) => {
            if let Err(e) = paths::write_private(&path, &json) {
                tracing::warn!("couldn't save the connection settings: {e}");
            }
        }
        Err(e) => tracing::warn!("couldn't save the connection settings: {e}"),
    }
}

pub(super) fn clear(server: &str) {
    if let Some((saved, _)) = load_file()
        && saved.has_secrets
        && let Ok(e) = entry(server)
    {
        let _ = e.delete_credential();
    }
    if let Ok(dir) = paths::config_dir() {
        let _ = std::fs::remove_file(dir.join(FILE));
    }
}

fn load_file() -> Option<(Saved, ())> {
    let path = paths::config_dir().ok()?.join(FILE);
    Some((serde_json::from_slice(&std::fs::read(path).ok()?).ok()?, ()))
}
