//! Makes, renews and removes the share link a second address is recognized by.

use std::time::Duration;

use chrono::Utc;

use super::{AddressCheck, Connection, ServerProof};
use crate::api::{ApiResult, HttpApi, PinepodsApi};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// Share links start at 60 days and can be extended by up to a year.
const INITIAL_DAYS: i64 = 60;
const EXTENSION_DAYS: i64 = 300;
const REMOVE_TIMEOUT: Duration = Duration::from_secs(4);

/// The current link renewed if the server still has it, otherwise a new one. `None`
/// when the account has no podcast episode to make a link for.
async fn make(api: &HttpApi, current: Option<ServerProof>) -> ApiResult<Option<ServerProof>> {
    let now = Utc::now().timestamp_millis();
    if let Some(current) = current
        && let Some(episode) = api.shared_episode(&current.key).await?
    {
        let mut expires = current.expires;
        if expires - now < INITIAL_DAYS * DAY_MS
            && api
                .extend_shared_link(&current.key, EXTENSION_DAYS)
                .await
                .is_ok()
        {
            expires += EXTENSION_DAYS * DAY_MS;
        }
        return Ok(Some(ServerProof {
            digests: ServerProof::digests_of(&current.key, &episode),
            key: current.key,
            expires,
        }));
    }
    let mut episodes = api.get_recent_episodes().await?;
    episodes.retain(|e| !e.is_youtube);
    if episodes.is_empty() {
        episodes = api.get_history().await?;
        episodes.retain(|e| !e.is_youtube);
    }
    let Some(episode) = episodes.first() else {
        return Ok(None);
    };
    let key = api.new_share_link(episode.episode_id).await?;
    let Some(episode) = api.shared_episode(&key).await? else {
        return Ok(None);
    };
    let mut expires = now + INITIAL_DAYS * DAY_MS;
    if api.extend_shared_link(&key, EXTENSION_DAYS).await.is_ok() {
        expires += EXTENSION_DAYS * DAY_MS;
    }
    Ok(Some(ServerProof {
        digests: ServerProof::digests_of(&key, &episode),
        key,
        expires,
    }))
}

/// Checks `address` and makes it the server's second address.
pub async fn add_alternate(connection: &Connection, api: &HttpApi, address: &str) -> AddressCheck {
    if connection.proof().is_none() {
        match make(api, None).await {
            Ok(proof) => connection.set_proof(proof),
            Err(e) => tracing::debug!("couldn't set up the server check: {e}"),
        }
    }
    connection.set_alternate(address).await
}

/// Removes the second address and its share link.
pub async fn remove_alternate(connection: &Connection, api: &HttpApi) {
    release(connection, api).await;
    connection.remove_alternate();
}

/// Takes the link off the server, while it can still be reached and signed in to.
pub async fn release(connection: &Connection, api: &HttpApi) {
    if let Some(proof) = connection.proof() {
        let _ = tokio::time::timeout(REMOVE_TIMEOUT, api.delete_shared_link(&proof.key)).await;
    }
}

/// Keeps the link usable for as long as the app runs.
pub(crate) async fn maintain(connection: std::sync::Arc<Connection>, api: HttpApi) {
    let mut changed = connection.subscribe();
    // A server that doesn't know a fresh link is another server and won't know the
    // next one either, so the link is only replaced once per launch.
    let mut replaced = false;
    loop {
        let info = connection.info();
        let rejected = info
            .results
            .values()
            .any(|r| *r == AddressCheck::DifferentServer);
        if info.active.is_some()
            && !(rejected && replaced)
            && connection.proof_needs_work(Utc::now().timestamp_millis())
        {
            let current = connection.proof();
            let before = current.as_ref().map(|p| p.key.clone());
            match make(&api, current).await {
                Ok(Some(next)) => {
                    replaced |= rejected;
                    let new = before.as_ref() != Some(&next.key);
                    connection.set_proof(Some(next));
                    if new {
                        connection.recheck().await;
                    }
                }
                Ok(None) => {}
                Err(e) => tracing::debug!("couldn't set up the server check: {e}"),
            }
        }
        if changed.changed().await.is_err() {
            return;
        }
        // Checks come in bursts when the network changes.
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}
