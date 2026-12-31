//! Telling the user's own server from whatever else answers at an address.
//!
//! Private addresses exist on many networks, so before credentials go to one, the
//! server there has to know an episode share link this app made. The link is public
//! by design: asking for it gives nothing away.

use std::time::Duration;

use reqwest::StatusCode;
use reqwest::header::HeaderMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

const CHECK_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_BODY: usize = 1024 * 1024;
const FIELDS: [&str; 4] = [
    "podcastname",
    "episodetitle",
    "episodeurl",
    "episodepubdate",
];

/// The link's key and digests of what it returns.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerProof {
    pub key: String,
    pub digests: Vec<String>,
    /// Unix milliseconds.
    pub expires: i64,
}

impl std::fmt::Debug for ServerProof {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ServerProof(expires {})", self.expires)
    }
}

impl ServerProof {
    pub fn digests_of(key: &str, episode: &Value) -> Vec<String> {
        FIELDS
            .iter()
            .filter_map(|field| {
                let value = episode.get(field)?.as_str().filter(|v| !v.is_empty())?;
                let digest = Sha256::digest(format!("{key}|{field}|{value}"));
                Some(digest.iter().map(|b| format!("{b:02x}")).collect())
            })
            .collect()
    }

    /// Two matching details are enough, so a publisher correcting a title doesn't
    /// look like a different server.
    pub fn matches(&self, body: &Value) -> bool {
        let Some(episode) = body.get("episode").filter(|e| e.is_object()) else {
            return false;
        };
        Self::digests_of(&self.key, episode)
            .iter()
            .filter(|d| self.digests.contains(d))
            .count()
            >= 2
    }
}

/// What was found at an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressCheck {
    /// It is the user's server.
    Ok,
    /// Nothing answered, or not in time.
    Unreachable,
    NotPinepods,
    /// A PinePods server that doesn't know this app's share link.
    DifferentServer,
    /// A PinePods server, but there's nothing to tell whether it is the user's.
    Unconfirmed,
}

/// Checks who answers at `address` without sending the API key.
///
/// The custom headers are held back too, unless the address is https and something
/// other than PinePods (an access proxy) answered: its certificate has then shown it
/// is the host the user entered. `confirmed` says an https address passed before.
pub(super) async fn check(
    http: &reqwest::Client,
    address: &str,
    proof: Option<&ServerProof>,
    headers: &HeaderMap,
    confirmed: bool,
) -> AddressCheck {
    let run = check_inner(http, address, proof, headers, confirmed);
    match tokio::time::timeout(CHECK_TIMEOUT, run).await {
        Ok(Ok(found)) => found,
        _ => AddressCheck::Unreachable,
    }
}

async fn check_inner(
    http: &reqwest::Client,
    address: &str,
    proof: Option<&ServerProof>,
    headers: &HeaderMap,
    confirmed: bool,
) -> reqwest::Result<AddressCheck> {
    let secure = address.starts_with("https://");
    let none = HeaderMap::new();
    let mut sent = &none;
    let url = format!("{address}/api/pinepods_check");
    let mut answer = get(http, &url, sent).await?;
    if !is_pinepods(&answer) && secure && !headers.is_empty() {
        sent = headers;
        answer = get(http, &url, sent).await?;
    }
    if !is_pinepods(&answer) {
        return Ok(if answer.0.is_server_error() {
            AddressCheck::Unreachable
        } else {
            AddressCheck::NotPinepods
        });
    }
    if secure && confirmed {
        return Ok(AddressCheck::Ok);
    }
    let Some(proof) = proof else {
        return Ok(AddressCheck::Unconfirmed);
    };
    let link = format!(
        "{address}/api/data/episode_by_url/{}",
        urlencoding::encode(&proof.key)
    );
    let (status, body) = get(http, &link, sent).await?;
    Ok(match status {
        StatusCode::OK if proof.matches(&body) => AddressCheck::Ok,
        StatusCode::OK | StatusCode::NOT_FOUND => AddressCheck::DifferentServer,
        _ => AddressCheck::Unreachable,
    })
}

fn is_pinepods((status, body): &(StatusCode, Value)) -> bool {
    *status == StatusCode::OK
        && body.get("pinepods_instance").and_then(Value::as_bool) == Some(true)
}

async fn get(
    http: &reqwest::Client,
    url: &str,
    headers: &HeaderMap,
) -> reqwest::Result<(StatusCode, Value)> {
    let mut response = http.get(url).headers(headers.clone()).send().await?;
    let status = response.status();
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > MAX_BODY {
            break;
        }
    }
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}
