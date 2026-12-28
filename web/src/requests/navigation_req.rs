//! The user's web menu and top bar shortcut, kept on the server.

use anyhow::{anyhow, Error};
use gloo_net::http::{Request, Response};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MenuPage {
    pub page: String,
    pub shown: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Navigation {
    /// Every page in order, hidden ones included. Empty for the default menu.
    #[serde(default)]
    pub menu: Vec<MenuPage>,
    /// The page the top bar's shortcut opens. None is the queue.
    #[serde(default)]
    pub shortcut: Option<String>,
}

async fn read(response: Response) -> Result<Navigation, Error> {
    if !response.ok() {
        return Err(anyhow!("{} {}", response.status(), response.status_text()));
    }
    Ok(response.json().await?)
}

pub async fn call_get_navigation(server: &str, api_key: &str) -> Result<Navigation, Error> {
    read(Request::get(&format!("{server}/api/data/navigation")).header("Api-Key", api_key).send().await?).await
}

pub async fn call_set_navigation(server: &str, api_key: &str, navigation: &Navigation) -> Result<Navigation, Error> {
    read(Request::put(&format!("{server}/api/data/navigation")).header("Api-Key", api_key).json(navigation)?.send().await?).await
}
