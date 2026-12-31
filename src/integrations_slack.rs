//! People's own Slack accounts, used through Slack's MCP server. An admin gives cedar one Slack
//! app (its client ID and secret); each person signs in to Slack through it, and only their own
//! runs act for that account, whether they are a key or a user a service key acts for. There is no
//! server's account here: with one, everyone would read and write as whoever connected it.
//!
//! The bot token's tools (see [`crate::tools::slack`]) are something else, and stay beside these.

use super::{Integrations, MAX_PENDING_STATES, MAX_SECRET_LEN, OAUTH_STATE_TTL, REQUEST_TIMEOUT};
use crate::config::SlackClientConfig;
use crate::error::AppError;
use crate::mcp::account_mcp_client;
use crate::mcp::oauth::{self, OAuthAuth, OAuthClient, TokenError};
use crate::secrets::{self, SecretStore};
use crate::tools::{AccountTools, SlackApi};
use anyhow::{anyhow, Result};
use chacha20poly1305::aead::rand_core::RngCore;
use chacha20poly1305::aead::OsRng;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Instant;

/// A sign-in under way: when it started and whose account it will be.
pub(super) struct PendingAccount {
    at: Instant,
    owner: String,
    sign_in: oauth::Pending,
}

impl Integrations {
    /// The Slack app people connect through: the environment's, else the saved one. One that can't
    /// be read is logged and left out, like the keys.
    pub(super) async fn slack_client_now(&self) -> Option<SlackClientConfig> {
        if let Some(client) = &self.cfg.slack_mcp.client {
            return Some(client.clone());
        }
        let secrets = self.secrets.as_ref()?;
        let saved = async {
            let Some(meta) = secrets.meta(secrets::SLACK_CLIENT).await? else { return Ok(None) };
            let client_id = meta["client_id"].as_str().ok_or_else(|| anyhow!("it has no client ID"))?.to_string();
            let secret = secrets.get(secrets::SLACK_CLIENT).await?;
            Ok::<_, anyhow::Error>(secret.map(|client_secret| SlackClientConfig { client_id, client_secret }))
        };
        saved.await.unwrap_or_else(|e| {
            tracing::warn!(error = %format!("{e:#}"), "ignoring the saved Slack app");
            None
        })
    }

    /// The Slack app, for the admin's status: never its secret.
    pub(super) fn slack_accounts_status(&self) -> Value {
        let mut status = match (&self.cfg.slack_mcp.client, self.slack_client.load_full()) {
            (Some(c), _) => json!({ "configured": true, "source": "env", "client_id": c.client_id }),
            (None, Some(c)) => json!({ "configured": true, "source": "ui", "client_id": c.client_id }),
            (None, None) => json!({ "configured": false, "source": null }),
        };
        status["enabled"] = json!(self.cfg.slack);
        // What the app has to be allowed to ask for.
        status["scopes"] = json!(self.cfg.slack_mcp.scopes);
        status
    }

    /// `client` as the OAuth client it is at Slack's authorization server, which is the origin of
    /// the MCP server.
    fn slack_oauth(&self, client: &SlackClientConfig) -> Result<OAuthClient, AppError> {
        let url = reqwest::Url::parse(&self.cfg.slack_mcp.url).map_err(|e| anyhow!("SLACK_MCP_URL: {e}"))?;
        Ok(OAuthClient {
            id: client.client_id.clone(),
            secret: Some(client.client_secret.clone()),
            issuer: url.origin().ascii_serialization(),
            scope: Some(self.cfg.slack_mcp.scopes.join(" ")),
        })
    }

    async fn begin_slack(&self, client: &OAuthClient, redirect_uri: &str, state: &str) -> Result<oauth::SignIn, AppError> {
        let cfg = &self.cfg.slack_mcp;
        let http = account_mcp_client()?;
        // Slack's own server is https; a mock on this computer needn't be.
        let private = cfg.url.starts_with("http://");
        oauth::begin(&http, &cfg.url, client, redirect_uri, state, private)
            .await
            .map_err(|e| AppError::BadGateway(format!("could not start signing in to Slack: {e}")))
    }

    /// The Slack tools of the account `owner` connected, if they connected one through the app the
    /// server still has.
    pub(super) async fn slack_account_tools(&self, owner: &str) -> Result<Option<AccountTools>> {
        let (true, Some(secrets), Some(client)) = (self.cfg.slack, &self.secrets, self.slack_client.load_full()) else {
            return Ok(None);
        };
        let name = secrets::slack_account_of(owner);
        if secrets.meta(&name).await?.is_none() {
            return Ok(None);
        }
        let client = self.slack_oauth(&client).map_err(|e| anyhow!("{e}"))?;
        let lock = self.mcp.oauth_lock(&name);
        let auth = OAuthAuth::for_account(&name, &self.cfg.slack_mcp.url, client, secrets.clone(), account_mcp_client()?, lock);
        Ok(Some(AccountTools::slack(&self.cfg, Arc::new(auth))?))
    }

    /// Save the Slack app people connect their accounts through, after checking with Slack that it
    /// takes the secret. The accounts connected through another app are disconnected.
    pub async fn set_slack_client(&self, client_id: &str, client_secret: &str) -> Result<(), AppError> {
        let secrets = self.writable(self.cfg.slack_mcp.client.is_some())?;
        self.slack_on()?;
        let (client_id, client_secret) = (client_id.trim(), client_secret.trim());
        for (what, v) in [("client_id", client_id), ("client_secret", client_secret)] {
            if v.is_empty() || v.len() > MAX_SECRET_LEN || v.chars().any(|c| c.is_control() || c == ' ') {
                return Err(AppError::BadRequest(format!("{what} is missing or malformed")));
            }
        }
        let client = SlackClientConfig { client_id: client_id.into(), client_secret: client_secret.into() };
        self.check_slack_client(&client).await?;

        let _guard = self.changing.lock().await;
        let same = secrets.meta(secrets::SLACK_CLIENT).await?.is_some_and(|m| m["client_id"] == client_id);
        secrets.put(secrets::SLACK_CLIENT, client_secret, &json!({ "client_id": client_id })).await?;
        if !same {
            forget_accounts(secrets).await?;
        }
        self.reload().await?;
        tracing::info!(client_id, "Slack app saved; people can connect their own accounts");
        Ok(())
    }

    /// Ask Slack to redeem a code that doesn't exist: an app it doesn't know, or a wrong secret, is
    /// refused as such; else the code is.
    async fn check_slack_client(&self, client: &SlackClientConfig) -> Result<(), AppError> {
        let client = self.slack_oauth(client)?;
        let sign_in = self.begin_slack(&client, "https://localhost/", "check").await?;
        match oauth::finish(&account_mcp_client()?, &sign_in.pending, "cedar-client-check", None, &client).await {
            Err(TokenError::ClientRefused(why)) => Err(AppError::BadRequest(format!(
                "Slack doesn't accept this client ID and secret ({why}); copy both from the app's Basic Information page"
            ))),
            Err(TokenError::Unreachable(why)) => {
                Err(AppError::BadGateway(format!("could not check the app with Slack, so it was not saved: {why}")))
            }
            Ok(_) | Err(TokenError::Refused(_) | TokenError::Declined(_)) => Ok(()),
        }
    }

    /// Forget the saved Slack app, and with it every account connected through it.
    pub async fn remove_slack_client(&self) -> Result<(), AppError> {
        let secrets = self.writable(self.cfg.slack_mcp.client.is_some())?;
        let _guard = self.changing.lock().await;
        if !secrets.delete(secrets::SLACK_CLIENT).await? {
            return Err(AppError::NotFound("no Slack app is saved"));
        }
        forget_accounts(secrets).await?;
        self.reload().await?;
        tracing::info!("Slack app removed");
        Ok(())
    }

    fn slack_on(&self) -> Result<(), AppError> {
        if self.cfg.slack {
            return Ok(());
        }
        Err(AppError::Conflict("Slack is off on the server (SLACK=off)".into()))
    }

    /// The app people connect through now, or why there is none.
    fn connectable_slack(&self) -> Result<Arc<SlackClientConfig>, AppError> {
        self.slack_on()?;
        self.slack_client.load_full().ok_or_else(|| {
            AppError::Conflict(
                "no Slack app is set up: an admin saves one under Settings → MCP servers, or sets SLACK_CLIENT_ID and SLACK_CLIENT_SECRET on the server".into(),
            )
        })
    }

    /// Start connecting `owner`'s own Slack account: the URL to send their browser to. Slack sends
    /// it back to `redirect_uri` with a code and the `state` made here, which works once.
    pub async fn slack_authorize(&self, owner: &str, redirect_uri: &str) -> Result<String, AppError> {
        let client = self.connectable_slack()?;
        self.writable(false)?;
        let redirect = reqwest::Url::parse(redirect_uri)
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https") && redirect_uri.len() <= 500)
            .ok_or_else(|| AppError::BadRequest("redirect_uri must be an http(s) URL".into()))?;
        let mut bytes = [0u8; 32];
        OsRng.fill_bytes(&mut bytes);
        let state = hex::encode(bytes);
        let sign_in = self.begin_slack(&self.slack_oauth(&client)?, redirect.as_str(), &state).await?;
        let mut pending = self.slack_sign_ins.lock().unwrap();
        // One at a time each, so nobody's attempts keep the others out.
        pending.retain(|_, p| p.at.elapsed() < OAUTH_STATE_TTL && p.owner != owner);
        if pending.len() >= MAX_PENDING_STATES {
            return Err(AppError::TooManyRequests(
                "too many Slack connections in progress; try again in a few minutes".into(),
            ));
        }
        pending.insert(state, PendingAccount { at: Instant::now(), owner: owner.into(), sign_in: sign_in.pending });
        Ok(sign_in.url)
    }

    /// Finish connecting a Slack account: trade the code for its tokens and keep them for whoever
    /// started the sign-in, which the `state` remembers.
    pub async fn slack_callback(&self, state: &str, code: &str) -> Result<Value, AppError> {
        let PendingAccount { owner, sign_in, .. } = self
            .slack_sign_ins
            .lock()
            .unwrap()
            .remove(state)
            .filter(|p| p.at.elapsed() < OAUTH_STATE_TTL)
            .ok_or_else(|| AppError::BadRequest("this Slack sign-in link is unknown, used, or expired; start again".into()))?;
        if code.is_empty() || code.len() > 2000 {
            return Err(AppError::BadRequest("code is missing or malformed".into()));
        }
        let secrets = self.writable(false)?;
        // The app the sign-in started with: an admin may have changed it since, or while the code
        // is traded.
        let same_client = || {
            let client = self.connectable_slack()?;
            if client.client_id != sign_in.client_id {
                return Err(AppError::Conflict("the server's Slack app changed since this sign-in started; start again".into()));
            }
            Ok(client)
        };
        let client = self.slack_oauth(&*same_client()?)?;
        let (tokens, said) = oauth::finish(&account_mcp_client()?, &sign_in, code, None, &client)
            .await
            .map_err(|e| AppError::BadRequest(format!("Slack did not finish the sign-in: {e}")))?;
        // Whose it is, for people to see. The sign-in names the workspace, but not the person.
        let api = SlackApi::new(tokens.access_token.clone(), self.cfg.slack_api_url.clone())?;
        let who = api.check_token(REQUEST_TIMEOUT).await.unwrap_or_else(|e| {
            tracing::warn!(error = %format!("{e:#}"), "asking Slack whose account was connected");
            json!({ "team": said["team"]["name"], "user": null })
        });
        let scopes: Vec<&str> =
            said["scope"].as_str().unwrap_or_default().split([',', ' ']).filter(|s| !s.is_empty()).collect();
        let about = json!({ "team": who["team"], "user": who["user"], "scopes": scopes });

        let name = secrets::slack_account_of(&owner);
        let _guard = self.changing.lock().await;
        same_client()?;
        {
            // After a renewal under way, which would otherwise save over the new tokens.
            let _tokens = self.mcp.oauth_lock(&name).lock_owned().await;
            oauth::save_tokens_as(secrets, &name, &tokens, about).await?;
        }
        self.forget_account_tools(Some(&owner));
        tracing::info!(owner, "someone's own Slack account connected");
        Ok(json!({ "team": who["team"], "user": who["user"] }))
    }

    /// `owner`'s own Slack account, for `GET /v1/slack`: whether one can be connected here
    /// (`available`, and why not), and the one that is. Never includes a secret.
    pub async fn slack_status_for(&self, owner: &str) -> Result<Value> {
        let unavailable = if !self.cfg.slack {
            Some("Slack is off on the server")
        } else if self.slack_client.load().is_none() {
            Some("The server has no Slack app for people's own accounts yet; an admin sets one up")
        } else {
            None
        };
        let mut status = json!({ "available": unavailable.is_none(), "reason": unavailable, "connected": false });
        let (None, Some(secrets)) = (unavailable, &self.secrets) else { return Ok(status) };
        if let Some(meta) = secrets.meta(&secrets::slack_account_of(owner)).await? {
            let granted: Vec<&str> =
                meta["scopes"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
            // Asked for now and not granted then: reconnecting gets them.
            let missing: Vec<&String> =
                self.cfg.slack_mcp.scopes.iter().filter(|s| !granted.contains(&s.as_str())).collect();
            status["connected"] = json!(true);
            status["team"] = meta["team"].clone();
            status["user"] = meta["user"].clone();
            status["scopes"] = meta["scopes"].clone();
            status["missing_scopes"] = json!(missing);
        }
        Ok(status)
    }

    /// Disconnect the Slack account `owner` connected.
    pub async fn remove_slack_for(&self, owner: &str) -> Result<(), AppError> {
        let secrets = self.writable(false)?;
        let name = secrets::slack_account_of(owner);
        // A sign-in still open would connect it again.
        self.slack_sign_ins.lock().unwrap().retain(|_, p| p.owner != owner);
        let _guard = self.changing.lock().await;
        let _tokens = self.mcp.oauth_lock(&name).lock_owned().await;
        if !secrets.delete(&name).await? {
            return Err(AppError::NotFound("no Slack account is connected"));
        }
        self.forget_account_tools(Some(owner));
        tracing::info!(owner, "someone's own Slack account disconnected");
        Ok(())
    }
}

/// Disconnect every Slack account: the app they were connected through is gone.
async fn forget_accounts(secrets: &SecretStore) -> Result<()> {
    let names = secrets.names_with_prefix(secrets::SLACK_ACCOUNT_PREFIX).await?;
    for name in &names {
        secrets.delete(name).await?;
    }
    if !names.is_empty() {
        tracing::info!(accounts = names.len(), "Slack accounts disconnected: the app changed");
    }
    Ok(())
}
