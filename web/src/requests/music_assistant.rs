// Music Assistant settings for the web client.
//
// The HTTP routes are in the server's OpenAPI document under the `music_assistant` tag. This module
// owns the request types, the error copy the settings page shows (tested here), and the yewdux store
// that speaker controls read `enabled` from.

use anyhow::Error;
use gloo_net::http::Request;
use serde::Deserialize;
use serde_json::{json, Value};
use yewdux::prelude::*;

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct MaSettings {
    pub enabled: bool,
    #[serde(default)]
    pub server_url: Option<String>,
    #[serde(default)]
    pub external_base_url: Option<String>,
    #[serde(default)]
    pub has_token: bool,
    #[serde(default)]
    pub connected: bool,
    #[serde(default)]
    pub server_version: Option<String>,
    #[serde(default)]
    pub schema_version: Option<i64>,
    #[serde(default)]
    pub warning: Option<String>,
    #[serde(default)]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct MaTestReport {
    pub ok: bool,
    pub detail: String,
    #[serde(default)]
    pub server_version: Option<String>,
    #[serde(default)]
    pub schema_version: Option<i64>,
    #[serde(default)]
    pub player_count: i64,
    #[serde(default)]
    pub warning: Option<String>,
}

/// Shared by the settings page and the speaker controls, which stay hidden until `enabled` is true.
#[derive(Default, Clone, PartialEq, Store)]
pub struct MusicAssistantState {
    pub loaded: bool,
    pub enabled: bool,
    pub connected: bool,
    pub server_version: Option<String>,
    pub warning: Option<String>,
    pub last_error: Option<String>,
}

pub fn apply_settings(view: &MaSettings) {
    Dispatch::<MusicAssistantState>::global().reduce_mut(|s| {
        s.loaded = true;
        s.enabled = view.enabled;
        s.connected = view.connected;
        s.server_version = view.server_version.clone();
        s.warning = view.warning.clone();
        s.last_error = view.last_error.clone();
    });
}

// ============================ Errors =====================================

/// Why a settings or test call failed, mapped to a short explanation in the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaProblem {
    /// External base URL is localhost, loopback, or link-local.
    LocalhostRejected,
    /// The Music Assistant WebSocket could not be opened.
    Unreachable,
    /// Playback can start and then stop because MA cannot fetch the stream.
    StreamHint,
    NotConfigured,
    AuthFailed,
    /// The server refuses the Music Assistant address until an admin trusts its network.
    NotTrusted,
    Other,
}

/// Result of a Test click: the probe outcome plus which explanations to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestExplanation {
    pub ok: bool,
    pub problems: Vec<MaProblem>,
    /// True when the form should repeat that MA must reach the stream URL.
    pub show_stream_hint: bool,
    pub detail: String,
}

/// Pull `message` out of an `{error, message, status_code}` body. Other text
/// is returned unchanged.
pub fn message_from_error_body(body: &str) -> String {
    let trimmed = body.trim();
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        if let Some(message) = value.get("message").and_then(Value::as_str) {
            let message = message.trim();
            if !message.is_empty() {
                return message.to_string();
            }
        }
    }
    trimmed.to_string()
}

/// Host of an http(s) URL, without port or brackets. Empty when it cannot be split.
pub fn external_host(raw: &str) -> String {
    let trimmed = raw.trim();
    let after_scheme = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);
    let hostport = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(after_scheme);
    let host = if let Some(rest) = hostport.strip_prefix('[') {
        rest.split(']').next().unwrap_or(rest)
    } else {
        hostport.split(':').next().unwrap_or(hostport)
    };
    host.trim().to_ascii_lowercase()
}

/// Client-side mirror of the server's external-base rejection, so the form can
/// explain the failure before the round trip. The server stays authoritative.
pub fn external_base_is_rejected(raw: &str) -> bool {
    let host = external_host(raw);
    if host.is_empty() {
        return false;
    }
    if host == "localhost"
        || host == "localhost.localdomain"
        || host.ends_with(".localhost")
        || host == "metadata.google.internal"
        || host.ends_with(".metadata.google.internal")
    {
        return true;
    }
    if host == "127.0.0.1" || host == "::1" || host == "0.0.0.0" || host == "::" {
        return true;
    }
    if host.starts_with("169.254.") {
        return true;
    }
    // fe80::/10, written without brackets after `external_host` strips them.
    let v6 = host.split('%').next().unwrap_or(&host);
    v6.starts_with("fe80:")
}

pub fn classify_ma_text(text: &str) -> MaProblem {
    let lower = text.to_ascii_lowercase();
    if lower.contains("trusted networks") {
        return MaProblem::NotTrusted;
    }
    if lower.contains("localhost")
        || lower.contains("loopback")
        || lower.contains("link-local")
        || lower.contains("must be a lan")
        || lower.contains("music assistant can reach")
    {
        return MaProblem::LocalhostRejected;
    }
    if lower.contains("could not connect")
        || lower.contains("timed out")
        || lower.contains("connection refused")
        || lower.contains("unreachable")
        || lower.contains("os error")
        || lower.contains("dns error")
        || lower.contains("network is unreachable")
    {
        return MaProblem::Unreachable;
    }
    if lower.contains("stream")
        && (lower.contains("reach") || lower.contains("fetch") || lower.contains("external"))
    {
        return MaProblem::StreamHint;
    }
    if lower.contains("not configured") || lower.contains("is required") {
        return MaProblem::NotConfigured;
    }
    if lower.contains("invalid or expired token")
        || lower.contains("authentication")
        || lower.contains("unauthorized")
        || (lower.contains("token") && (lower.contains("invalid") || lower.contains("expired")))
    {
        return MaProblem::AuthFailed;
    }
    MaProblem::Other
}

fn push_unique(problems: &mut Vec<MaProblem>, problem: MaProblem) {
    if !problems.contains(&problem) {
        problems.push(problem);
    }
}

/// Combine the typed external base URL with the probe (or the HTTP error text).
pub fn explain_test(external_base: &str, probe: Result<&MaTestReport, &str>) -> TestExplanation {
    let mut problems = Vec::new();
    let mut details: Vec<String> = Vec::new();
    if external_base_is_rejected(external_base) {
        push_unique(&mut problems, MaProblem::LocalhostRejected);
        push_unique(&mut problems, MaProblem::StreamHint);
    }
    match probe {
        Ok(report) => {
            if let Some(warning) = report.warning.as_deref().filter(|w| !w.is_empty()) {
                details.push(warning.to_string());
            }
            if !report.detail.is_empty() {
                details.push(report.detail.clone());
            }
            if !report.ok {
                push_unique(&mut problems, classify_ma_text(&report.detail));
            }
            let blocking = problems.iter().any(|p| *p != MaProblem::StreamHint);
            TestExplanation {
                ok: report.ok && !blocking,
                problems,
                show_stream_hint: true,
                detail: details.join(" — "),
            }
        }
        Err(err) => {
            let message = message_from_error_body(err);
            let problem = classify_ma_text(&message);
            push_unique(&mut problems, problem);
            if problem == MaProblem::LocalhostRejected || problem == MaProblem::StreamHint {
                push_unique(&mut problems, MaProblem::StreamHint);
            }
            if !message.is_empty() {
                details.push(message);
            }
            TestExplanation {
                ok: false,
                show_stream_hint: problems.contains(&MaProblem::StreamHint)
                    || problems.contains(&MaProblem::LocalhostRejected),
                problems,
                detail: details.join(" — "),
            }
        }
    }
}

// ============================ HTTP =======================================

fn nonempty(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

async fn error_from_response(response: gloo_net::http::Response) -> Error {
    let status = response.status();
    let body = response
        .text()
        .await
        .unwrap_or_else(|_| String::from("Failed to read error message"));
    let message = message_from_error_body(&body);
    Error::msg(format!("{status}: {message}"))
}

pub async fn get_settings(
    server_name: &str,
    api_key: &str,
    user_id: i32,
) -> Result<MaSettings, Error> {
    let url = format!("{server_name}/api/data/music_assistant/settings?user_id={user_id}");
    let response = Request::get(&url).header("Api-Key", api_key).send().await?;
    if response.ok() {
        Ok(response.json().await?)
    } else {
        Err(error_from_response(response).await)
    }
}

pub async fn save_settings(
    server_name: &str,
    api_key: &str,
    user_id: i32,
    enabled: bool,
    server_url: &str,
    external_base_url: &str,
    token: &str,
    clear_token: bool,
) -> Result<MaSettings, Error> {
    let url = format!("{server_name}/api/data/music_assistant/settings");
    let body = json!({
        "user_id": user_id,
        "enabled": enabled,
        "server_url": nonempty(server_url),
        "external_base_url": nonempty(external_base_url),
        "token": nonempty(token),
        "clear_token": clear_token,
    });
    let response = Request::put(&url)
        .header("Api-Key", api_key)
        .header("Content-Type", "application/json")
        .body(body.to_string())?
        .send()
        .await?;
    if response.ok() {
        Ok(response.json().await?)
    } else {
        Err(error_from_response(response).await)
    }
}

pub async fn test_connection(
    server_name: &str,
    api_key: &str,
    user_id: i32,
    server_url: &str,
    external_base_url: &str,
    token: &str,
) -> Result<MaTestReport, Error> {
    let url = format!("{server_name}/api/data/music_assistant/test");
    let body = json!({
        "user_id": user_id,
        "server_url": nonempty(server_url),
        "external_base_url": nonempty(external_base_url),
        "token": nonempty(token),
    });
    let response = Request::post(&url)
        .header("Api-Key", api_key)
        .header("Content-Type", "application/json")
        .body(body.to_string())?
        .send()
        .await?;
    if response.ok() {
        Ok(response.json().await?)
    } else {
        Err(error_from_response(response).await)
    }
}

/// Reload the settings. Safe to call with no session: it does nothing.
pub fn refresh_music_assistant() {
    let app = Dispatch::<crate::components::context::AppState>::global().get();
    let Some(auth) = app.auth_details.as_ref() else {
        return;
    };
    let Some(api_key) = auth.api_key.clone() else {
        return;
    };
    let Some(user) = app.user_details.as_ref() else {
        return;
    };
    let server = auth.server_name.clone();
    let user_id = user.UserID;
    wasm_bindgen_futures::spawn_local(async move {
        match get_settings(&server, &api_key, user_id).await {
            Ok(view) => apply_settings(&view),
            Err(err) => {
                web_sys::console::warn_1(&format!("music assistant settings: {err}").into());
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_bindgen_test::wasm_bindgen_test;

    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    #[cfg_attr(not(target_arch = "wasm32"), test)]
    fn error_body_uses_message_and_leaves_plain_text() {
        let body = r#"{"error":"Bad request","message":"Bad request: external base URL must be a LAN or public host Music Assistant can reach, not localhost","status_code":400}"#;
        assert!(message_from_error_body(body).contains("not localhost"));
        assert_eq!(
            message_from_error_body("timed out connecting"),
            "timed out connecting"
        );
    }

    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    #[cfg_attr(not(target_arch = "wasm32"), test)]
    fn localhost_external_urls_are_rejected() {
        assert!(external_base_is_rejected("http://localhost:8040"));
        assert!(external_base_is_rejected("http://127.0.0.1:8040"));
        assert!(external_base_is_rejected("http://[::1]:8040"));
        assert!(external_base_is_rejected("http://app.localhost"));
        assert!(external_base_is_rejected("http://169.254.1.1"));
        assert!(external_base_is_rejected("http://[fe80::1]/"));
        assert!(!external_base_is_rejected("http://192.168.1.10:8040"));
        assert!(!external_base_is_rejected("https://pods.example.com"));
        assert!(!external_base_is_rejected(""));
    }

    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    #[cfg_attr(not(target_arch = "wasm32"), test)]
    fn classify_known_failures() {
        assert_eq!(
            classify_ma_text("external base URL must be a LAN or public host Music Assistant can reach, not localhost"),
            MaProblem::LocalhostRejected
        );
        assert_eq!(
            classify_ma_text("could not connect: connection refused"),
            MaProblem::Unreachable
        );
        assert_eq!(
            classify_ma_text("timed out connecting to Music Assistant"),
            MaProblem::Unreachable
        );
        assert_eq!(
            classify_ma_text("Music Assistant cannot fetch the stream URL"),
            MaProblem::StreamHint
        );
        assert_eq!(
            classify_ma_text("a Music Assistant token is required to enable the connection"),
            MaProblem::NotConfigured
        );
        assert_eq!(
            classify_ma_text("Invalid or expired token"),
            MaProblem::AuthFailed
        );
        assert_eq!(
            classify_ma_text("Music Assistant server refused: host 'localhost' resolves to 127.0.0.1, a private/reserved address not in this server's trusted networks. An admin can allow it under Settings → Admin → Trusted networks."),
            MaProblem::NotTrusted
        );
    }

    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    #[cfg_attr(not(target_arch = "wasm32"), test)]
    fn explain_test_surfaces_localhost_and_unreachable() {
        let probe = MaTestReport {
            ok: false,
            detail: "could not connect: connection refused".into(),
            server_version: None,
            schema_version: None,
            player_count: 0,
            warning: None,
        };
        let explained = explain_test("http://localhost:8040", Ok(&probe));
        assert!(!explained.ok);
        assert!(explained.problems.contains(&MaProblem::LocalhostRejected));
        assert!(explained.problems.contains(&MaProblem::Unreachable));
        assert!(explained.show_stream_hint);

        let server_err = r#"{"message":"Bad request: external base URL must be a LAN or public host Music Assistant can reach, not localhost"}"#;
        let explained = explain_test("http://192.168.1.10:8040", Err(server_err));
        assert!(explained.problems.contains(&MaProblem::LocalhostRejected));
        assert!(explained.show_stream_hint);
    }

    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
    #[cfg_attr(not(target_arch = "wasm32"), test)]
    fn explain_test_success_keeps_the_stream_hint() {
        let probe = MaTestReport {
            ok: true,
            detail: "connected, 2 player(s)".into(),
            server_version: Some("2.10.3".into()),
            schema_version: Some(80),
            player_count: 2,
            warning: None,
        };
        let explained = explain_test("http://192.168.1.10:8040", Ok(&probe));
        assert!(explained.ok);
        assert!(explained.problems.is_empty());
        assert!(explained.show_stream_hint);
        assert!(explained.detail.contains("2 player"));
    }
}
