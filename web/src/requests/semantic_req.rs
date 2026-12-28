//! Searching transcripts by meaning: the admin's switch and the state of its index.

use gloo_net::http::{Request, Response};
use serde::{Deserialize, Serialize};

use crate::components::labels::creds;

#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct SemanticStatus {
    pub enabled: bool,
    /// There's something to do it with.
    pub supported: bool,
    /// `off`, `indexing`, `ready` or `waiting`.
    pub state: String,
    /// Why indexing stopped: `unreachable` or `failed`.
    pub problem: Option<String>,
    pub indexed: i64,
    pub transcripts: i64,
    pub bytes: i64,
}

#[derive(Serialize)]
struct Switch {
    enabled: bool,
    delete_index: bool,
}

fn url(server: &str) -> String {
    format!("{server}/api/data/semantic_search")
}

/// The server's own words when it refuses.
async fn read(sent: Result<Response, gloo_net::Error>) -> Result<SemanticStatus, String> {
    let response = sent.map_err(|e| e.to_string())?;
    if response.ok() {
        return response.json().await.map_err(|e| e.to_string());
    }
    #[derive(Deserialize)]
    struct Body {
        message: Option<String>,
        error: Option<String>,
    }
    let body = response.json::<Body>().await.ok();
    Err(body.and_then(|b| b.message.or(b.error)).unwrap_or_else(|| response.status().to_string()))
}

/// Fails for users who aren't admins, and on older servers.
pub async fn call_semantic_status() -> Result<SemanticStatus, String> {
    let (server, key, _) = creds().ok_or("not signed in")?;
    read(Request::get(&url(&server)).header("Api-Key", &key).send().await).await
}

pub async fn call_set_semantic(enabled: bool, delete_index: bool) -> Result<SemanticStatus, String> {
    let (server, key, _) = creds().ok_or("not signed in")?;
    let request =
        Request::post(&url(&server)).header("Api-Key", &key).json(&Switch { enabled, delete_index }).map_err(|e| e.to_string())?;
    read(request.send().await).await
}

pub async fn call_delete_semantic_index() -> Result<SemanticStatus, String> {
    let (server, key, _) = creds().ok_or("not signed in")?;
    read(Request::delete(&url(&server)).header("Api-Key", &key).send().await).await
}
