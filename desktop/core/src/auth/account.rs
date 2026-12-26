//! The signed-in account's own details: names, password, MFA and API keys, through
//! the same endpoints the web app's account settings use.

use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::AuthState;
use super::auth_manager::hash_password;
use crate::api::http::build_client;
use crate::api::{ApiError, ApiResult};
use crate::net::Client;

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ApiKeyInfo {
    pub apikeyid: i32,
    #[serde(default)]
    pub userid: i32,
    #[serde(default)]
    pub username: String,
    pub lastfourdigits: String,
    #[serde(default)]
    pub created: String,
    /// Set on keys that only read RSS feeds.
    #[serde(default)]
    pub podcastids: Vec<i32>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct MfaSetup {
    pub secret: String,
    /// The `otpauth://` QR code as an SVG document.
    pub qr_code_svg: String,
}

#[derive(Deserialize)]
struct ApiInfoResponse {
    api_info: Vec<ApiKeyInfo>,
}

#[derive(Deserialize)]
struct MfaEnabled {
    mfa_enabled: bool,
}

#[derive(Deserialize)]
struct Verified {
    verified: bool,
}

#[derive(Deserialize)]
struct NewKey {
    api_key: String,
}

#[derive(Serialize)]
struct DeleteKey {
    api_id: String,
    user_id: String,
}

#[derive(Clone)]
pub struct Account {
    client: Client,
    server: String,
    api_key: String,
    user_id: i32,
}

impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Account")
            .field("server", &self.server)
            .field("user_id", &self.user_id)
            .finish_non_exhaustive()
    }
}

impl Account {
    pub fn new(auth: &AuthState) -> reqwest::Result<Self> {
        Ok(Self::with_client(build_client()?, auth))
    }

    pub fn with_client(client: Client, auth: &AuthState) -> Self {
        Self {
            client,
            server: auth.server_name.trim_end_matches('/').to_string(),
            api_key: auth.api_key.clone(),
            user_id: auth.user_details.UserID,
        }
    }

    async fn send<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> ApiResult<T> {
        let mut req = self
            .client
            .request(method, format!("{}{path}", self.server))
            .header("Api-Key", &self.api_key);
        if let Some(body) = body {
            req = req.json(&body);
        }
        let resp = req.send().await?;
        let status = resp.status();
        let bytes = resp.bytes().await?;
        if status == StatusCode::UNAUTHORIZED {
            return Err(ApiError::Unauthorized);
        }
        if !status.is_success() {
            // 403 here is the server refusing the change (like deleting the key in use),
            // not a revoked key: keep its reason.
            return Err(ApiError::Status {
                endpoint: path.to_string(),
                status: status.as_u16(),
                message: detail(&bytes),
            });
        }
        serde_json::from_slice(&bytes).map_err(|source| ApiError::Decode {
            endpoint: path.to_string(),
            source,
        })
    }

    pub async fn set_fullname(&self, name: &str) -> ApiResult<()> {
        let path = format!(
            "/api/data/set_fullname/{}?new_name={}",
            self.user_id,
            urlencoding::encode(name)
        );
        self.send::<serde_json::Value>(Method::PUT, &path, None)
            .await
            .map(drop)
    }

    pub async fn set_username(&self, username: &str) -> ApiResult<()> {
        let body = json!({ "user_id": self.user_id, "new_username": username });
        self.send::<serde_json::Value>(Method::PUT, "/api/data/user/set_username", Some(body))
            .await
            .map(drop)
    }

    pub async fn set_email(&self, email: &str) -> ApiResult<()> {
        let body = json!({ "user_id": self.user_id, "new_email": email });
        self.send::<serde_json::Value>(Method::PUT, "/api/data/user/set_email", Some(body))
            .await
            .map(drop)
    }

    /// The server stores what it's sent as the hash, so the password is hashed here,
    /// as the web app does.
    pub async fn set_password(&self, password: &str) -> anyhow::Result<()> {
        let body = json!({ "hash_pw": hash_password(password)? });
        let path = format!("/api/data/set_password/{}", self.user_id);
        self.send::<serde_json::Value>(Method::PUT, &path, Some(body))
            .await?;
        Ok(())
    }

    pub async fn mfa_enabled(&self) -> ApiResult<bool> {
        let path = format!("/api/data/check_mfa_enabled/{}", self.user_id);
        let r: MfaEnabled = self.send(Method::GET, &path, None).await?;
        Ok(r.mfa_enabled)
    }

    /// Starts turning MFA on: a new secret, kept by the server until a code from it
    /// is confirmed with [`confirm_mfa`](Self::confirm_mfa).
    pub async fn start_mfa(&self) -> ApiResult<MfaSetup> {
        let path = format!("/api/data/generate_mfa_secret/{}", self.user_id);
        self.send(Method::GET, &path, None).await
    }

    /// Checks a code from the new secret; when it's right the server turns MFA on.
    pub async fn confirm_mfa(&self, code: &str) -> ApiResult<bool> {
        let body = json!({ "user_id": self.user_id, "mfa_code": code });
        let r: Verified = self
            .send(Method::POST, "/api/data/verify_temp_mfa", Some(body))
            .await?;
        Ok(r.verified)
    }

    pub async fn disable_mfa(&self) -> ApiResult<()> {
        let body = json!({ "user_id": self.user_id });
        self.send::<serde_json::Value>(Method::DELETE, "/api/data/delete_mfa", Some(body))
            .await
            .map(drop)
    }

    /// The account's API keys, RSS-only ones left out.
    pub async fn api_keys(&self) -> ApiResult<Vec<ApiKeyInfo>> {
        let path = format!("/api/data/get_api_info/{}", self.user_id);
        let r: ApiInfoResponse = self.send(Method::GET, &path, None).await?;
        Ok(r.api_info
            .into_iter()
            .filter(|k| k.podcastids.is_empty())
            .collect())
    }

    /// Makes a key; the whole key is only ever shown now.
    pub async fn create_api_key(&self) -> ApiResult<String> {
        let body = json!({ "user_id": self.user_id, "rssonly": false });
        let r: NewKey = self
            .send(Method::POST, "/api/data/create_api_key", Some(body))
            .await?;
        Ok(r.api_key)
    }

    /// The server refuses to delete the key this app signs in with, and the last one.
    pub async fn delete_api_key(&self, key_id: i32) -> ApiResult<()> {
        let body = DeleteKey {
            api_id: key_id.to_string(),
            user_id: self.user_id.to_string(),
        };
        let body = serde_json::to_value(body).expect("plain struct");
        self.send::<serde_json::Value>(Method::DELETE, "/api/data/delete_api_key", Some(body))
            .await
            .map(drop)
    }

    /// Whether `key` ends in these four characters: the key this app signed in with.
    pub fn is_current_key(&self, key: &ApiKeyInfo) -> bool {
        self.api_key.ends_with(&key.lastfourdigits)
    }
}

/// The shortest password the web app accepts.
pub const MIN_PASSWORD_LEN: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PasswordProblem {
    TooShort,
    Mismatch,
}

/// Checks a new password and its confirmation, as the web app does.
pub fn check_new_password(password: &str, confirm: &str) -> Result<(), PasswordProblem> {
    if password != confirm {
        Err(PasswordProblem::Mismatch)
    } else if password.chars().count() < MIN_PASSWORD_LEN {
        Err(PasswordProblem::TooShort)
    } else {
        Ok(())
    }
}

/// `something@somewhere.tld`, with no spaces: the web app's check.
pub fn looks_like_email(email: &str) -> bool {
    let Some((name, domain)) = email.split_once('@') else {
        return false;
    };
    let fine = |s: &str| !s.is_empty() && !s.contains(char::is_whitespace) && !s.contains('@');
    fine(name)
        && fine(domain)
        && domain
            .rsplit_once('.')
            .is_some_and(|(host, tld)| !host.is_empty() && !tld.is_empty())
}

fn detail(body: &[u8]) -> String {
    serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| {
            ["detail", "error", "message"]
                .iter()
                .find_map(|k| v.get(k).and_then(|m| m.as_str()).map(str::to_string))
        })
        .unwrap_or_else(|| String::from_utf8_lossy(body).chars().take(200).collect())
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{body_json, header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::auth::{GetApiDetails, GetUserDetails};

    async fn account() -> (MockServer, Account) {
        let server = MockServer::start().await;
        let auth = AuthState {
            server_name: server.uri(),
            api_key: "secret-key-wxyz".into(),
            user_details: GetUserDetails {
                UserID: 7,
                Fullname: None,
                Username: None,
                Email: None,
            },
            server_details: GetApiDetails::default(),
        };
        (server, Account::new(&auth).unwrap())
    }

    fn ok(body: serde_json::Value) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(body)
    }

    #[tokio::test]
    async fn changes_names() {
        let (server, account) = account().await;
        Mock::given(method("PUT"))
            .and(path("/api/data/set_fullname/7"))
            .and(query_param("new_name", "Ann Lee"))
            .and(header("Api-Key", "secret-key-wxyz"))
            .respond_with(ok(json!({"detail": "Fullname updated."})))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/api/data/user/set_username"))
            .and(body_json(json!({"user_id": 7, "new_username": "ann"})))
            .respond_with(ok(json!({"detail": "Username updated."})))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/api/data/user/set_email"))
            .and(body_json(
                json!({"user_id": 7, "new_email": "a@example.com"}),
            ))
            .respond_with(ok(json!({"detail": "Email updated."})))
            .expect(1)
            .mount(&server)
            .await;
        account.set_fullname("Ann Lee").await.unwrap();
        account.set_username("ann").await.unwrap();
        account.set_email("a@example.com").await.unwrap();
    }

    #[tokio::test]
    async fn sends_a_hashed_password() {
        let (server, account) = account().await;
        Mock::given(method("PUT"))
            .and(path("/api/data/set_password/7"))
            .respond_with(ok(json!({"detail": "Password updated."})))
            .expect(1)
            .mount(&server)
            .await;
        account.set_password("hunter22").await.unwrap();
        let sent = &server.received_requests().await.unwrap()[0];
        let body: serde_json::Value = serde_json::from_slice(&sent.body).unwrap();
        let hash = body["hash_pw"].as_str().unwrap();
        assert!(hash.starts_with("$argon2"), "{hash}");
        assert!(!hash.contains("hunter22"));
    }

    #[tokio::test]
    async fn turns_mfa_on_and_off() {
        let (server, account) = account().await;
        Mock::given(method("GET"))
            .and(path("/api/data/check_mfa_enabled/7"))
            .respond_with(ok(json!({"mfa_enabled": false})))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/data/generate_mfa_secret/7"))
            .respond_with(ok(json!({"secret": "ABC", "qr_code_svg": "<svg/>"})))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/data/verify_temp_mfa"))
            .and(body_json(json!({"user_id": 7, "mfa_code": "123456"})))
            .respond_with(ok(json!({"verified": true})))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/api/data/delete_mfa"))
            .respond_with(ok(json!({"success": true})))
            .expect(1)
            .mount(&server)
            .await;
        assert!(!account.mfa_enabled().await.unwrap());
        let setup = account.start_mfa().await.unwrap();
        assert_eq!(setup.secret, "ABC");
        assert!(account.confirm_mfa("123456").await.unwrap());
        account.disable_mfa().await.unwrap();
    }

    #[tokio::test]
    async fn manages_api_keys() {
        let (server, account) = account().await;
        Mock::given(method("GET"))
            .and(path("/api/data/get_api_info/7"))
            .respond_with(ok(json!({"api_info": [
                {"apikeyid": 1, "userid": 7, "username": "ann", "lastfourdigits": "wxyz",
                 "created": "2026-01-02T03:04:05", "podcastids": []},
                {"apikeyid": 2, "userid": 7, "username": "ann", "lastfourdigits": "abcd",
                 "created": "2026-02-02T03:04:05", "podcastids": [4]},
                {"apikeyid": 3, "userid": 7, "username": "ann", "lastfourdigits": "efgh",
                 "created": "2026-03-02T03:04:05"}
            ]})))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/data/create_api_key"))
            .and(body_json(json!({"user_id": 7, "rssonly": false})))
            .respond_with(ok(json!({"api_key": "new-key"})))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/api/data/delete_api_key"))
            .and(body_json(json!({"api_id": "3", "user_id": "7"})))
            .respond_with(ok(json!({"detail": "API key deleted."})))
            .expect(1)
            .mount(&server)
            .await;
        let keys = account.api_keys().await.unwrap();
        assert_eq!(keys.iter().map(|k| k.apikeyid).collect::<Vec<_>>(), [1, 3]);
        assert!(account.is_current_key(&keys[0]));
        assert!(!account.is_current_key(&keys[1]));
        assert_eq!(account.create_api_key().await.unwrap(), "new-key");
        account.delete_api_key(3).await.unwrap();
    }

    #[test]
    fn checks_new_details() {
        assert_eq!(check_new_password("abcdef", "abcdef"), Ok(()));
        assert_eq!(
            check_new_password("abc", "abc"),
            Err(PasswordProblem::TooShort)
        );
        assert_eq!(
            check_new_password("abcdef", "abcdeg"),
            Err(PasswordProblem::Mismatch)
        );
        assert!(looks_like_email("ann@example.com"));
        for bad in [
            "ann",
            "ann@",
            "@example.com",
            "ann@example",
            "a n@example.com",
            "a@b@c.d",
        ] {
            assert!(!looks_like_email(bad), "{bad}");
        }
    }

    #[tokio::test]
    async fn keeps_the_servers_reason_for_refusing() {
        let (server, account) = account().await;
        Mock::given(method("DELETE"))
            .and(path("/api/data/delete_api_key"))
            .respond_with(ResponseTemplate::new(403).set_body_json(
                json!({"detail": "You cannot delete the API key that is currently in use."}),
            ))
            .mount(&server)
            .await;
        match account.delete_api_key(1).await {
            Err(ApiError::Status {
                status: 403,
                message,
                ..
            }) => {
                assert!(message.contains("currently in use"))
            }
            other => panic!("{other:?}"),
        }
    }
}
