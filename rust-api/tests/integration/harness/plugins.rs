//! Plugins and their tokens.

use pinepods_api::services::plugins::{self, Scope};

use super::app::{TestApp, TestUser};

pub struct TestPlugin {
    pub id: i32,
    pub user_id: i32,
    pub token: String,
}

impl TestApp {
    pub async fn enable_plugins(&self) {
        plugins::set_enabled(&self.state, true).await.expect("turn plugins on");
    }

    /// Turn plugins on and make one for `user`. Send its token with `.bearer(&plugin.token)`.
    pub async fn plugin(&self, user: &TestUser, scopes: &[Scope]) -> TestPlugin {
        self.enable_plugins().await;
        let (plugin, token) = plugins::create(&self.state, user.id, "Test plugin", scopes).await.expect("create a plugin");
        TestPlugin { id: plugin.id, user_id: user.id, token }
    }
}

/// What the server logs, at every level.
#[derive(Clone, Default)]
pub struct Log(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Log {
    /// Capture what this thread logs until the guard is dropped. For tests on one thread.
    pub fn capture() -> (Log, (tracing::subscriber::DefaultGuard, tracing::Dispatch)) {
        let log = Log::default();
        let writer = log.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::new("trace"))
            .with_writer(move || writer.clone())
            .finish();
        // With only one subscriber alive, a log line another test reaches first is off for good.
        let second = tracing::Dispatch::new(tracing_subscriber::registry());
        (log, (tracing::subscriber::set_default(subscriber), second))
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}
