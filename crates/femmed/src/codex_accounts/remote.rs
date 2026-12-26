//! The two calls the daemon makes to ChatGPT: an account's usage, and a refresh of its tokens.
//! [`Http`] is the real one; the tests put a fake behind [`Remote`]. Errors never carry a token:
//! they say what kind of failure it was, and the HTTP status.

use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};

/// The read-only usage endpoint codex itself uses.
pub const USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";
/// The OAuth token endpoint (refresh_token grant).
pub const TOKEN_URL: &str = "https://auth.openai.com/oauth/token";
/// codex's OAuth client id for ChatGPT sign-ins.
pub const CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const WAIT: Duration = Duration::from_secs(20);

/// Why a call failed, as far as the account logic needs to know.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// The access token was refused (401 from usage): refresh it and ask again.
    Unauthorized,
    /// The refresh token is no longer good (invalid_grant, reused, or 401): sign in again.
    Revoked,
    /// Anything else. The text names the step and the status, never a token.
    Other(String),
}

/// What a refresh sent back. A `None` field keeps the stored value. Debug shows no token.
#[derive(Clone, PartialEq, Eq)]
pub struct Refreshed {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub id_token: Option<String>,
}

impl std::fmt::Debug for Refreshed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Refreshed").finish_non_exhaustive()
    }
}

/// The network, behind a trait so the tests never reach ChatGPT.
#[async_trait]
pub trait Remote: Send + Sync {
    /// `GET wham/usage` for one account: the answer as JSON.
    async fn usage(&self, access: &str, account_id: &str) -> Result<Value, Failure>;
    /// `POST oauth/token` with the refresh_token grant.
    async fn refresh(&self, refresh_token: &str) -> Result<Refreshed, Failure>;
}

/// The real network: reqwest with rustls, a 20-second wait per call.
pub struct Http {
    client: reqwest::Client,
}

impl Http {
    pub fn new() -> Http {
        let client = reqwest::Client::builder()
            .timeout(WAIT)
            .user_agent("femmed")
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Http { client }
    }
}

impl Default for Http {
    fn default() -> Http {
        Http::new()
    }
}

fn transport(e: reqwest::Error) -> Failure {
    Failure::Other(format!("network: {}", e.without_url()))
}

/// The error code of an OAuth or API error body: `{"error": "x"}` or `{"error": {"code": "x"}}`.
fn error_code(v: &Value) -> Option<&str> {
    v["error"].as_str().or_else(|| v["error"]["code"].as_str())
}

#[async_trait]
impl Remote for Http {
    async fn usage(&self, access: &str, account_id: &str) -> Result<Value, Failure> {
        let resp = self
            .client
            .get(USAGE_URL)
            .bearer_auth(access)
            .header("chatgpt-account-id", account_id)
            .header("accept", "application/json")
            .send()
            .await
            .map_err(transport)?;
        match resp.status().as_u16() {
            200..=299 => resp
                .json::<Value>()
                .await
                .map_err(|_| Failure::Other("usage: the answer was not JSON".into())),
            401 => Err(Failure::Unauthorized),
            code => Err(Failure::Other(format!("usage: HTTP {code}"))),
        }
    }

    async fn refresh(&self, refresh_token: &str) -> Result<Refreshed, Failure> {
        let body = json!({
            "client_id": CLIENT_ID,
            "grant_type": "refresh_token",
            "refresh_token": refresh_token,
        });
        let resp = self
            .client
            .post(TOKEN_URL)
            .json(&body)
            .send()
            .await
            .map_err(transport)?;
        let status = resp.status().as_u16();
        if (200..300).contains(&status) {
            let v: Value = resp
                .json()
                .await
                .map_err(|_| Failure::Other("refresh: the answer was not JSON".into()))?;
            let access = v["access_token"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| Failure::Other("refresh: no access token in the answer".into()))?;
            let keep = |k: &str| v[k].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
            return Ok(Refreshed {
                access_token: access.to_owned(),
                refresh_token: keep("refresh_token"),
                id_token: keep("id_token"),
            });
        }
        let code = resp.json::<Value>().await.ok();
        let code = code.as_ref().and_then(error_code);
        let revoked = matches!(
            code,
            Some(
                "invalid_grant"
                    | "refresh_token_expired"
                    | "refresh_token_reused"
                    | "refresh_token_invalidated"
            )
        );
        if revoked || status == 401 {
            Err(Failure::Revoked)
        } else {
            Err(Failure::Other(format!("refresh: HTTP {status}")))
        }
    }
}
