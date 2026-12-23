//! What an MCP request carries to be let in, as a port ([`McpAuth`]) with four adapters: nothing,
//! fixed headers an admin gave, a Google access token refreshed as it expires, and the tokens of
//! an OAuth sign-in ([`super::oauth::OAuthAuth`]).

use super::{cut, http_client, AUTH_TIMEOUT};
use crate::config::GoogleOAuthConfig;
use anyhow::{bail, Context, Result};
use async_trait::async_trait;
use reqwest::header::{HeaderName, HeaderValue, AUTHORIZATION};
use serde::Deserialize;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

/// Refresh the access token this long before Google says it expires.
const EXPIRY_MARGIN: Duration = Duration::from_secs(60);

/// The credentials of one server's requests.
#[async_trait]
pub trait McpAuth: Send + Sync {
    /// The headers to add to every request (`Authorization` included).
    async fn headers(&self) -> Result<Vec<(HeaderName, HeaderValue)>>;
    /// The server refused what `headers` gave: forget any cached credential. `true` when asking
    /// again can give something different (a fresh token), so one more try makes sense.
    async fn invalidate(&self) -> bool;
}

/// No credentials at all.
pub struct NoAuth;

#[async_trait]
impl McpAuth for NoAuth {
    async fn headers(&self) -> Result<Vec<(HeaderName, HeaderValue)>> {
        Ok(Vec::new())
    }

    async fn invalidate(&self) -> bool {
        false
    }
}

/// Headers an admin gave, sent as they are. Refused, they stay refused: there is nothing to
/// refresh.
pub struct StaticHeaders(Vec<(HeaderName, HeaderValue)>);

impl StaticHeaders {
    /// Every value is marked sensitive, so reqwest and hyper never print it.
    pub fn new(headers: Vec<(HeaderName, HeaderValue)>) -> Self {
        Self(
            headers
                .into_iter()
                .map(|(k, mut v)| {
                    v.set_sensitive(true);
                    (k, v)
                })
                .collect(),
        )
    }
}

#[async_trait]
impl McpAuth for StaticHeaders {
    async fn headers(&self) -> Result<Vec<(HeaderName, HeaderValue)>> {
        Ok(self.0.clone())
    }

    async fn invalidate(&self) -> bool {
        false
    }
}

/// A Google account's access token, as `Authorization: Bearer`.
pub struct GoogleAuth(pub Arc<GoogleOAuth>);

#[async_trait]
impl McpAuth for GoogleAuth {
    async fn headers(&self) -> Result<Vec<(HeaderName, HeaderValue)>> {
        let token = self.0.token(AUTH_TIMEOUT).await?;
        let mut value = HeaderValue::from_str(&format!("Bearer {token}"))
            .context("the Google access token can't be sent in a header")?;
        value.set_sensitive(true);
        Ok(vec![(AUTHORIZATION, value)])
    }

    async fn invalidate(&self) -> bool {
        self.0.invalidate().await;
        true
    }
}

/// Access tokens for one Google account, refreshed when they are about to expire.
pub struct GoogleOAuth {
    http: reqwest::Client,
    cfg: GoogleOAuthConfig,
    cached: Mutex<Option<(String, Instant)>>,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: Option<u64>,
}

impl GoogleOAuth {
    pub fn new(cfg: GoogleOAuthConfig) -> Result<Self> {
        Ok(Self {
            http: http_client()?,
            cfg,
            cached: Mutex::new(None),
        })
    }

    /// A valid access token, refreshed first if the cached one is missing or about to expire.
    pub async fn token(&self, timeout: Duration) -> Result<String> {
        let mut cached = self.cached.lock().await;
        if let Some((token, expires)) = cached.as_ref() {
            if Instant::now() + EXPIRY_MARGIN < *expires {
                return Ok(token.clone());
            }
        }
        let resp = cedar_egress::send("Google sign-in", self
            .http
            .post(&self.cfg.token_url)
            .form(&[
                ("grant_type", "refresh_token"),
                ("client_id", &self.cfg.client_id),
                ("client_secret", &self.cfg.client_secret),
                ("refresh_token", &self.cfg.refresh_token),
            ])
            .timeout(timeout)
        )
            .await
            .context("requesting a Google access token")?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            // `invalid_grant` means the refresh token was revoked or expired: only a new one helps.
            bail!(
                "Google refused to issue an access token ({status}): {}",
                cut(&body)
            );
        }
        let body: TokenResponse = resp.json().await.context("reading the Google token")?;
        let expires = Instant::now() + Duration::from_secs(body.expires_in.unwrap_or(3600));
        *cached = Some((body.access_token.clone(), expires));
        Ok(body.access_token)
    }

    /// Forget the cached token, after a server rejected it.
    pub async fn invalidate(&self) {
        *self.cached.lock().await = None;
    }
}
