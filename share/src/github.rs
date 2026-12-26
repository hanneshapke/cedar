//! What the program asks GitHub: who signed in, who a nominated name is, and who has starred the
//! repository. The OAuth app asks for no scopes and the visitor's token is used once, to read
//! who they are, and then dropped; everything else is public data read with the app's own
//! credentials (which get the authenticated rate limit).

use crate::config::Config;
use anyhow::{anyhow, bail, Result};
use async_trait::async_trait;
use reqwest::StatusCode;
use serde_json::Value;
use std::collections::HashMap;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub struct GhUser {
    pub id: i64,
    pub login: String,
    /// Unix seconds.
    pub created_at: i64,
    pub followers: i64,
    pub public_repos: i64,
    /// A person's account, not an organization or a bot.
    pub is_user: bool,
}

#[async_trait]
pub trait GitHub: Send + Sync {
    /// Where to send a visitor to sign in; GitHub returns them to our callback with `state`.
    fn authorize_url(&self, state: &str) -> String;
    /// Turn the callback's code into the account that signed in.
    async fn exchange(&self, code: &str) -> Result<GhUser>;
    async fn user(&self, login: &str) -> Result<Option<GhUser>>;
    /// When `login` starred the repository, if it is among their 100 most recent stars.
    async fn recent_star(&self, login: &str) -> Result<Option<i64>>;
    /// Everyone who has starred the repository: account id → when (Unix seconds).
    async fn stargazers(&self) -> Result<HashMap<i64, i64>>;
}

pub struct HttpGitHub {
    http: reqwest::Client,
    client_id: String,
    client_secret: String,
    repo: String,
    redirect_uri: String,
}

const API: &str = "https://api.github.com";
const STAR_JSON: &str = "application/vnd.github.star+json";

impl HttpGitHub {
    pub fn new(cfg: &Config) -> Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .user_agent("cedar-share")
            .build()?;
        Ok(HttpGitHub {
            http,
            client_id: cfg.github_client_id.clone(),
            client_secret: cfg.github_client_secret.clone(),
            repo: cfg.repo.clone(),
            redirect_uri: format!("{}/v1/auth/github/callback", cfg.public_url),
        })
    }

    /// A public read, as the app.
    fn get(&self, url: String) -> reqwest::RequestBuilder {
        self.http
            .get(url)
            .basic_auth(&self.client_id, Some(&self.client_secret))
            .header("X-GitHub-Api-Version", "2022-11-28")
    }
}

fn unix(s: Option<&str>) -> i64 {
    s.and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.timestamp())
        .unwrap_or(0)
}

fn parse_user(v: &Value) -> Result<GhUser> {
    Ok(GhUser {
        id: v["id"]
            .as_i64()
            .ok_or_else(|| anyhow!("GitHub user without id"))?,
        login: v["login"]
            .as_str()
            .ok_or_else(|| anyhow!("GitHub user without login"))?
            .to_string(),
        created_at: unix(v["created_at"].as_str()),
        followers: v["followers"].as_i64().unwrap_or(0),
        public_repos: v["public_repos"].as_i64().unwrap_or(0),
        is_user: v["type"].as_str() == Some("User"),
    })
}

/// A GitHub login: 1 to 39 letters, digits or single hyphens.
pub fn valid_login(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 39
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !s.starts_with('-')
        && !s.ends_with('-')
}

#[async_trait]
impl GitHub for HttpGitHub {
    fn authorize_url(&self, state: &str) -> String {
        format!(
            "https://github.com/login/oauth/authorize?client_id={}&redirect_uri={}&state={}&allow_signup=false",
            self.client_id,
            crate::urlencode(&self.redirect_uri),
            state
        )
    }

    async fn exchange(&self, code: &str) -> Result<GhUser> {
        let token: Value = self
            .http
            .post("https://github.com/login/oauth/access_token")
            .header("Accept", "application/json")
            .form(&[
                ("client_id", self.client_id.as_str()),
                ("client_secret", self.client_secret.as_str()),
                ("code", code),
                ("redirect_uri", self.redirect_uri.as_str()),
            ])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let token = token["access_token"]
            .as_str()
            .ok_or_else(|| anyhow!("GitHub gave no access token"))?;
        let user: Value = self
            .http
            .get(format!("{API}/user"))
            .bearer_auth(token)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        parse_user(&user)
    }

    async fn user(&self, login: &str) -> Result<Option<GhUser>> {
        if !valid_login(login) {
            return Ok(None);
        }
        let resp = self.get(format!("{API}/users/{login}")).send().await?;
        if resp.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        Ok(Some(parse_user(&resp.error_for_status()?.json().await?)?))
    }

    async fn recent_star(&self, login: &str) -> Result<Option<i64>> {
        if !valid_login(login) {
            return Ok(None);
        }
        let resp = self
            .get(format!(
                "{API}/users/{login}/starred?per_page=100&sort=created&direction=desc"
            ))
            .header("Accept", STAR_JSON)
            .send()
            .await?;
        if resp.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let stars: Vec<Value> = resp.error_for_status()?.json().await?;
        Ok(stars
            .iter()
            .find(|s| {
                s["repo"]["full_name"]
                    .as_str()
                    .is_some_and(|n| n.eq_ignore_ascii_case(&self.repo))
            })
            .map(|s| unix(s["starred_at"].as_str())))
    }

    async fn stargazers(&self) -> Result<HashMap<i64, i64>> {
        let mut all = HashMap::new();
        // GitHub serves at most 400 pages of a list (40,000 stargazers). Past that, the oldest
        // stars are what is listed, so a sweep would see newer ones as missing: stop with an error
        // rather than revoke anyone on a partial list.
        for page in 1..=400 {
            let resp = self
                .get(format!(
                    "{API}/repos/{}/stargazers?per_page=100&page={page}",
                    self.repo
                ))
                .header("Accept", STAR_JSON)
                .send()
                .await?;
            let stars: Vec<Value> = resp.error_for_status()?.json().await?;
            for s in &stars {
                if let Some(id) = s["user"]["id"].as_i64() {
                    all.insert(id, unix(s["starred_at"].as_str()));
                }
            }
            if stars.len() < 100 {
                return Ok(all);
            }
        }
        bail!("more stargazers than GitHub lists (40,000): the star sweep needs another source")
    }
}
