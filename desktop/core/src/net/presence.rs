//! Whether the server can be reached, kept current while the app runs.
//!
//! A request that fails on the way there raises a doubt, and a small request of its own
//! settles it. While the server is away, that request is repeated until it's back.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

use super::Connection;
use crate::api::{ApiError, HttpApi, PinepodsApi};
use crate::outbox::Outbox;

const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
/// Between the two tries it takes to call the server away.
const SECOND_TRY: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 1500 });
/// Between tries while it's away.
const AWAY_CHECK: Duration = Duration::from_millis(if cfg!(test) { 50 } else { 15_000 });
/// A server that answers the check but fails other requests isn't asked again sooner.
const SETTLE: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 5000 });

/// How things stand when the services start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Start {
    #[default]
    Reached,
    Away,
    /// Away for good, for development.
    Pretend,
}

#[derive(Clone)]
pub struct Presence {
    api: HttpApi,
    outbox: Outbox,
    pretend: bool,
    away: Arc<watch::Sender<bool>>,
}

impl Presence {
    pub fn new(api: HttpApi, outbox: Outbox, start: Start) -> Self {
        Self {
            api,
            outbox,
            pretend: start == Start::Pretend,
            away: Arc::new(watch::channel(start != Start::Reached).0),
        }
    }

    pub fn is_away(&self) -> bool {
        *self.away.borrow()
    }

    /// Whether the server is away, as it changes.
    pub fn subscribe(&self) -> watch::Receiver<bool> {
        self.away.subscribe()
    }

    /// Asks the server now. True when it can be reached.
    pub async fn check(&self) -> bool {
        let reached = self.probe().await;
        self.set(!reached);
        reached
    }

    async fn probe(&self) -> bool {
        if self.pretend {
            return false;
        }
        match tokio::time::timeout(PROBE_TIMEOUT, self.api.get_theme()).await {
            Err(_) | Ok(Err(ApiError::Network(_) | ApiError::NotServer)) => false,
            // A proxy speaking for a server that isn't running.
            Ok(Err(ApiError::Status { status, .. })) => !is_gateway(status),
            Ok(_) => true,
        }
    }

    fn set(&self, away: bool) {
        let changed = self
            .away
            .send_if_modified(|now| std::mem::replace(now, away) != away);
        if !changed {
            return;
        }
        if away {
            tracing::warn!("the server can't be reached; carrying on offline");
        } else {
            tracing::info!("the server is back");
            self.outbox.retry();
        }
    }

    pub(crate) async fn watch(self, connection: Arc<Connection>) {
        let mut doubts = connection.doubts();
        loop {
            if self.is_away() {
                tokio::time::sleep(AWAY_CHECK).await;
                self.check().await;
                continue;
            }
            if doubts.changed().await.is_err() {
                return;
            }
            if !self.probe().await {
                tokio::time::sleep(SECOND_TRY).await;
                self.check().await;
            }
            tokio::time::sleep(SETTLE).await;
            // Those checks raise doubts of their own.
            doubts.borrow_and_update();
        }
    }
}

pub(super) fn is_gateway(status: u16) -> bool {
    matches!(status, 502..=504)
}
