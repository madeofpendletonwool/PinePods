//! Public demo mode: "Try the demo" on the login page, and how long a demo account has left.

use anyhow::Error;
use gloo_net::http::Request;
use serde::Deserialize;

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct DemoStatus {
    pub enabled: bool,
    pub session_minutes: i64,
}

#[derive(Deserialize, Debug, Clone)]
pub struct DemoSession {
    pub user_id: i32,
    pub api_key: String,
}

#[derive(Deserialize)]
struct DemoSessionInfo {
    expires_at: Option<i64>,
}

/// Whether this server is a public demo. Older servers don't know the endpoint: not a demo.
pub async fn call_demo_status(server_name: &str) -> DemoStatus {
    let url = format!("{}/api/data/demo_status", server_name);
    let fetched = async {
        let response = Request::get(&url).send().await.ok()?;
        if !response.ok() {
            return None;
        }
        response.json::<DemoStatus>().await.ok()
    };
    fetched.await.unwrap_or(DemoStatus { enabled: false, session_minutes: 0 })
}

/// Create a throwaway demo account. The error is the server's message (demo full, too many).
pub async fn call_start_demo_session(server_name: &str) -> Result<DemoSession, Error> {
    let url = format!("{}/api/data/demo_session", server_name);
    let response = Request::post(&url).send().await?;
    if response.ok() {
        return Ok(response.json().await?);
    }
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    Err(Error::msg(server_message(status, &body)))
}

/// When the signed-in demo account is deleted (seconds since 1970); `None` for a normal account.
pub async fn call_get_demo_session(server_name: &str, api_key: &str) -> Result<Option<i64>, Error> {
    let url = format!("{}/api/data/demo_session", server_name);
    let response = Request::get(&url).header("Api-Key", api_key).send().await?;
    if response.status() == 404 {
        // A server from before demo mode.
        return Ok(None);
    }
    if !response.ok() {
        return Err(Error::msg(format!("HTTP {}", response.status())));
    }
    Ok(response.json::<DemoSessionInfo>().await?.expires_at)
}

fn server_message(status: u16, body: &str) -> String {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|json| json.get("message")?.as_str().map(str::to_string))
        // The server prefixes its kind of error ("Service unavailable: ..."); the rest is the
        // sentence meant for people.
        .map(|m| m.split_once(": ").map_or(m.clone(), |(_, rest)| rest.to_string()))
        .unwrap_or_else(|| format!("Couldn't start the demo (HTTP {status})"))
}
