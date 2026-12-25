//! What an MCP request carries to be let in, as a port ([`McpAuth`]) with four adapters: nothing,
//! fixed headers an admin gave, a Google access token refreshed as it expires, and the tokens of
//! an OAuth sign-in ([`super::oauth::OAuthAuth`]).

use super::{cut, http_client, AUTH_TIMEOUT};
use crate::config::GoogleOAuthConfig;
use anyhow::{anyhow, bail, Context, Result};
use async_trait::async_trait;
use reqwest::header::{HeaderName, HeaderValue, AUTHORIZATION};
use serde::Deserialize;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Refresh the access token this long before Google says it expires.
const EXPIRY_MARGIN: Duration = Duration::from_secs(60);

/// The credentials of one server's requests.
#[async_trait]
pub trait McpAuth: Send + Sync {
    /// Make the credentials ready to send: a token due is renewed here. Called under the scope of
    /// whoever asks the server something, so what it sends is recorded as theirs (see
    /// `cedar_egress`); rmcp sends the requests from tasks of its own. A caller that gives up
    /// leaves at most the renewal it began, which goes on [`to_the_end`].
    async fn prepare(self: Arc<Self>) -> Result<Prepared>;
    /// The server refused a request made ready as `prepared`: forget its credential, unless
    /// another request has replaced it since. `true` when asking again can give something
    /// different (a fresh token), so one more try makes sense. Waits for no renewal under way.
    async fn invalidate(&self, prepared: &Prepared) -> bool;
}

/// Renew a token with `work` in a task of its own, recorded as the caller's, which goes on to its
/// end when the caller gives up: a refresh token may be good for one use only, and the one that
/// replaces it is saved then.
pub(super) async fn to_the_end<T: Send + 'static>(work: impl Future<Output = Result<T>> + Send + 'static) -> Result<T> {
    tokio::spawn(cedar_egress::scope_opt(cedar_egress::current(), work)).await?
}

/// What [`McpAuth::prepare`] made ready for a request: the headers it carries, and the token among
/// them, if any, for [`McpAuth::invalidate`] to tell the one a server refused from one asked for
/// since.
#[derive(Clone)]
pub struct Prepared {
    headers: Vec<(HeaderName, HeaderValue)>,
    token: Option<String>,
    at: Instant,
}

impl Prepared {
    /// `headers`, and `token`, if any, as `Authorization: Bearer`.
    pub(super) fn new(mut headers: Vec<(HeaderName, HeaderValue)>, token: Option<String>) -> Result<Self> {
        if let Some(token) = &token {
            let mut value = HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(|_| anyhow!("the access token can't be sent in a header"))?;
            value.set_sensitive(true);
            headers.push((AUTHORIZATION, value));
        }
        Ok(Self { headers, token, at: Instant::now() })
    }

    /// The headers of the request (`Authorization` included).
    pub fn headers(&self) -> &[(HeaderName, HeaderValue)] {
        &self.headers
    }

    pub(super) fn token(&self) -> Option<&str> {
        self.token.as_deref()
    }

    /// When it was made ready.
    pub(super) fn at(&self) -> Instant {
        self.at
    }
}

/// No credentials at all.
pub struct NoAuth;

#[async_trait]
impl McpAuth for NoAuth {
    async fn prepare(self: Arc<Self>) -> Result<Prepared> {
        Prepared::new(Vec::new(), None)
    }

    async fn invalidate(&self, _: &Prepared) -> bool {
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
    async fn prepare(self: Arc<Self>) -> Result<Prepared> {
        Prepared::new(self.0.clone(), None)
    }

    async fn invalidate(&self, _: &Prepared) -> bool {
        false
    }
}

/// A Google account's access token, as `Authorization: Bearer`.
pub struct GoogleAuth(pub Arc<GoogleOAuth>);

#[async_trait]
impl McpAuth for GoogleAuth {
    async fn prepare(self: Arc<Self>) -> Result<Prepared> {
        Prepared::new(Vec::new(), Some(self.0.token(AUTH_TIMEOUT).await?))
    }

    async fn invalidate(&self, prepared: &Prepared) -> bool {
        if let Some(token) = prepared.token() {
            self.0.refused(token);
        }
        true
    }
}

/// Access tokens for one Google account, refreshed when they are about to expire.
pub struct GoogleOAuth {
    http: reqwest::Client,
    cfg: GoogleOAuthConfig,
    /// The last token, and when it expires. Locked only to read or replace it.
    cached: Mutex<Option<(String, Instant)>>,
    /// Held while Google is asked for a token: one request at a time.
    asking: Arc<tokio::sync::Mutex<()>>,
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
            asking: Arc::default(),
        })
    }

    /// A valid access token, refreshed first if the cached one is missing or about to expire.
    /// `timeout` counts the wait for another caller's refresh too; one that gives up while it
    /// waits asks Google nothing.
    pub async fn token(self: &Arc<Self>, timeout: Duration) -> Result<String> {
        let token = async {
            let turn = self.asking.clone().lock_owned().await;
            if let Some(token) = self.cached() {
                return Ok(token);
            }
            let google = self.clone();
            to_the_end(async move {
                let _turn = turn;
                google.ask().await
            })
            .await
        };
        tokio::time::timeout(timeout, token).await.context("Google did not give an access token in time")?
    }

    /// The cached token, unless it is about to expire.
    fn cached(&self) -> Option<String> {
        let cached = self.cached.lock().unwrap();
        cached.as_ref().filter(|(_, expires)| Instant::now() + EXPIRY_MARGIN < *expires).map(|(token, _)| token.clone())
    }

    /// Another access token from Google, cached.
    async fn ask(&self) -> Result<String> {
        let resp = cedar_egress::send("Google sign-in", self
            .http
            .post(&self.cfg.token_url)
            .form(&[
                ("grant_type", "refresh_token"),
                ("client_id", &self.cfg.client_id),
                ("client_secret", &self.cfg.client_secret),
                ("refresh_token", &self.cfg.refresh_token),
            ])
            .timeout(AUTH_TIMEOUT)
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
        *self.cached.lock().unwrap() = Some((body.access_token.clone(), expires));
        Ok(body.access_token)
    }

    /// Forget `token`, which a server refused, unless another has replaced it since: a request
    /// refused after it was renewed refused the one before.
    pub fn refused(&self, token: &str) {
        let mut cached = self.cached.lock().unwrap();
        if cached.as_ref().is_some_and(|(cached, _)| cached == token) {
            *cached = None;
        }
    }
}
