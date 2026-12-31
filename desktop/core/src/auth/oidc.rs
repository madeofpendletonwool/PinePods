//! Signing in through the server's OIDC providers.
//!
//! The provider's page opens in the system browser. After signing in there, the
//! server sends the browser to `pinepods://auth/callback?api_key=…&state=…`, the link
//! the server allows for apps, and the app hands that link to [`read_callback`].

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

/// Where the server sends the browser after an OIDC sign-in started by an app.
pub const CALLBACK_LINK: &str = "pinepods://auth/callback";

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct OidcProvider {
    pub provider_id: i32,
    pub provider_name: String,
    pub client_id: String,
    pub authorization_url: String,
    pub scope: String,
    #[serde(default)]
    pub button_color: String,
    #[serde(default)]
    pub button_text: String,
    #[serde(default)]
    pub button_text_color: String,
    #[serde(default)]
    pub icon_svg: Option<String>,
}

impl OidcProvider {
    /// What the button says: the server's text, else the provider's name.
    pub fn label(&self) -> &str {
        if self.button_text.trim().is_empty() {
            &self.provider_name
        } else {
            &self.button_text
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct OidcProviders {
    pub providers: Vec<OidcProvider>,
    /// The server only takes OIDC sign-ins.
    #[serde(default)]
    pub disable_standard_login: bool,
}

#[derive(Serialize)]
pub(crate) struct StoreStateRequest<'a> {
    pub state: &'a str,
    pub client_id: &'a str,
    pub origin_url: &'a str,
    pub code_verifier: &'a str,
    pub redirect_uri: &'a str,
}

/// A sign-in waiting in the browser.
#[derive(Clone, PartialEq)]
pub struct PendingOidc {
    pub server: String,
    pub state: String,
}

impl std::fmt::Debug for PendingOidc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingOidc")
            .field("server", &self.server)
            .finish_non_exhaustive()
    }
}

/// A fresh sign-in's secrets: the `state`, and a PKCE verifier with its S256
/// challenge (always sent, so providers that enforce PKCE accept it).
pub(crate) struct Secrets {
    pub state: String,
    pub verifier: String,
    pub challenge: String,
}

impl Secrets {
    pub fn new() -> anyhow::Result<Self> {
        let mut state = [0u8; 16];
        let mut verifier = [0u8; 32];
        getrandom::fill(&mut state).map_err(|e| anyhow::anyhow!("no randomness: {e}"))?;
        getrandom::fill(&mut verifier).map_err(|e| anyhow::anyhow!("no randomness: {e}"))?;
        let verifier = URL_SAFE_NO_PAD.encode(verifier);
        Ok(Self {
            state: state.iter().map(|b| format!("{b:02x}")).collect(),
            challenge: pkce_challenge(&verifier),
            verifier,
        })
    }
}

/// `base64url(sha256(verifier))`, unpadded (RFC 7636).
pub fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// The provider's sign-in page for this sign-in.
pub fn authorization_url(
    provider: &OidcProvider,
    redirect_uri: &str,
    state: &str,
    challenge: &str,
) -> String {
    let separator = if provider.authorization_url.contains('?') {
        '&'
    } else {
        '?'
    };
    format!(
        "{}{separator}client_id={}&redirect_uri={}&scope={}&response_type=code&state={state}&code_challenge={challenge}&code_challenge_method=S256",
        provider.authorization_url,
        urlencoding::encode(&provider.client_id),
        urlencoding::encode(redirect_uri),
        urlencoding::encode(&provider.scope),
    )
}

/// What a returned sign-in link means.
#[derive(Debug, PartialEq)]
pub enum Callback {
    SignedIn {
        server: String,
        api_key: String,
    },
    /// The server's error code, like `no_access`.
    Failed(String),
    /// The link belongs to some other sign-in.
    Mismatch,
}

/// True for `pinepods://auth/callback` with or without a query.
pub fn is_callback(link: &str) -> bool {
    link.strip_prefix(CALLBACK_LINK)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('?'))
}

/// One query parameter of a link, decoded; empty values count as missing.
pub fn query_param(link: &str, name: &str) -> Option<String> {
    let query = link.split_once('?')?.1;
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        (key == name)
            .then(|| {
                urlencoding::decode(&value.replace('+', " "))
                    .ok()
                    .map(|v| v.into_owned())
            })
            .flatten()
            .filter(|v| !v.is_empty())
    })
}

/// Checks a returned link against the sign-in started here. The server's error
/// links carry no state, so they're taken while a sign-in is waiting.
pub fn read_callback(link: &str, pending: &PendingOidc) -> Callback {
    if !is_callback(link) {
        return Callback::Mismatch;
    }
    if let Some(code) = query_param(link, "error") {
        return Callback::Failed(code);
    }
    match (query_param(link, "api_key"), query_param(link, "state")) {
        (Some(api_key), Some(state)) if state == pending.state => Callback::SignedIn {
            server: pending.server.clone(),
            api_key,
        },
        _ => Callback::Mismatch,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(url: &str) -> OidcProvider {
        OidcProvider {
            provider_id: 1,
            provider_name: "Auth".into(),
            client_id: "pine pods".into(),
            authorization_url: url.into(),
            scope: "openid email".into(),
            button_color: "#000".into(),
            button_text: String::new(),
            button_text_color: "#fff".into(),
            icon_svg: None,
        }
    }

    #[test]
    fn pkce_matches_the_rfc_example() {
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn secrets_are_fresh_each_time() {
        let a = Secrets::new().unwrap();
        let b = Secrets::new().unwrap();
        assert_eq!(a.state.len(), 32);
        assert_ne!(a.state, b.state);
        assert_eq!(a.challenge, pkce_challenge(&a.verifier));
    }

    #[test]
    fn builds_the_authorization_url() {
        let url = authorization_url(
            &provider("https://id.example.com/auth"),
            "https://pods.example.com/api/auth/callback",
            "s1",
            "c1",
        );
        assert_eq!(
            url,
            "https://id.example.com/auth?client_id=pine%20pods&redirect_uri=https%3A%2F%2Fpods.example.com%2Fapi%2Fauth%2Fcallback&scope=openid%20email&response_type=code&state=s1&code_challenge=c1&code_challenge_method=S256"
        );
        let url = authorization_url(&provider("https://id.example.com/auth?x=1"), "r", "s", "c");
        assert!(url.starts_with("https://id.example.com/auth?x=1&client_id="));
    }

    #[test]
    fn reads_returned_links() {
        let pending = PendingOidc {
            server: "https://pods.example.com".into(),
            state: "abc".into(),
        };
        assert_eq!(
            read_callback("pinepods://auth/callback?api_key=k%2B1&state=abc", &pending),
            Callback::SignedIn {
                server: pending.server.clone(),
                api_key: "k+1".into()
            }
        );
        assert_eq!(
            read_callback("pinepods://auth/callback?error=no_access", &pending),
            Callback::Failed("no_access".into())
        );
        assert_eq!(
            read_callback("pinepods://auth/callback?api_key=k&state=other", &pending),
            Callback::Mismatch
        );
        assert_eq!(
            read_callback("pinepods://auth/callbackevil?api_key=k&state=abc", &pending),
            Callback::Mismatch
        );
        assert_eq!(
            read_callback("pinepods://auth/callback?api_key=&state=abc", &pending),
            Callback::Mismatch
        );
    }
}
