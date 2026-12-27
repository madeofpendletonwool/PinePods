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
