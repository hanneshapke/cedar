//! The Doubleword side: one Doubleword user per person, one API key for it, and credit
//! transactions on its balance. This is the Control Layer's management API (`/admin/api/v1`,
//! see the `dwctl` crate), called with a platform key:
//!
//! - `POST /users` `{username, email, display_name, roles}` → `{id}`
//! - `GET  /users?search=` → `{data: [{id, username}]}`
//! - `POST /users/{id}/api-keys` `{name, description, purpose: "realtime"}` → `{id, key}`
//! - `DELETE /users/{id}/api-keys/{key_id}` (an account that took its star or post down)
//! - `DELETE /users/{id}` (an account deleted by its owner; Doubleword scrubs the name and email)
//! - `POST /transactions` `{user_id, transaction_type: "admin_grant" | "admin_removal", amount, source_id, description}`
//! - `GET  /transactions?user_id=&limit=1` → `{page_start_balance}` (the balance now)
//!
//! `source_id` is unique at Doubleword, so a grant that is sent twice lands once.

use crate::config::Config;
use anyhow::{anyhow, bail, Context, Result};
use async_trait::async_trait;
use reqwest::StatusCode;
use serde_json::{json, Value};
use std::time::Duration;

#[async_trait]
pub trait Doubleword: Send + Sync {
    /// The Doubleword user for a GitHub account, created if there is none. Returns its id.
    async fn ensure_user(&self, github_id: i64, login: &str) -> Result<String>;
    /// A new API key for the user: `(key id, the key itself)`.
    async fn create_key(&self, user_id: &str) -> Result<(String, String)>;
    /// Add `cents` to the user's balance. `source_id` makes it happen once.
    async fn grant(&self, user_id: &str, cents: i64, source_id: &str) -> Result<()>;
    async fn delete_key(&self, user_id: &str, key_id: &str) -> Result<()>;
    /// Take back what is left on the user's balance, at most `max_cents` (what this program
    /// put there). Returns how much was taken.
    async fn reclaim(&self, user_id: &str, max_cents: i64, source_id: &str) -> Result<i64>;
    /// Delete the user. One that is gone already counts as deleted.
    async fn delete_user(&self, user_id: &str) -> Result<()>;
}

pub struct HttpDoubleword {
    http: reqwest::Client,
    base: String,
    key: String,
    email_domain: String,
}

/// What Doubleword said when it refused, short enough for a log line. Its error bodies name the
/// missing permission or the field it did not like; they hold no secrets.
fn why(v: &Value) -> String {
    let text = ["message", "error", "detail"]
        .iter()
        .find_map(|k| v[*k].as_str().map(String::from))
        .unwrap_or_else(|| {
            if v.is_null() {
                String::new()
            } else {
                v.to_string()
            }
        });
    let text: String = text.chars().take(300).collect();
    if text.is_empty() {
        text
    } else {
        format!(": {text}")
    }
}

fn dollars(cents: i64) -> String {
    format!("{}.{:02}", cents / 100, cents % 100)
}

impl HttpDoubleword {
    pub fn new(cfg: &Config) -> Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .user_agent("cedar-share")
            .build()?;
        Ok(HttpDoubleword {
            http,
            base: cfg.doubleword_url.clone(),
            key: cfg.doubleword_key.clone(),
            email_domain: cfg.doubleword_email_domain.clone(),
        })
    }

    async fn send(&self, req: reqwest::RequestBuilder, what: &str) -> Result<(StatusCode, Value)> {
        let resp = req
            .bearer_auth(&self.key)
            .send()
            .await
            .with_context(|| format!("Doubleword: {what}"))?;
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        Ok((status, serde_json::from_str(&body).unwrap_or(Value::Null)))
    }

    async fn transaction(
        &self,
        user_id: &str,
        kind: &str,
        cents: i64,
        source_id: &str,
    ) -> Result<()> {
        let body = json!({ "user_id": user_id, "transaction_type": kind, "amount": dollars(cents), "source_id": source_id, "description": "Cedar share program" });
        let (status, v) = self
            .send(
                self.http
                    .post(format!("{}/transactions", self.base))
                    .json(&body),
                kind,
            )
            .await?;
        // A conflict is this same transaction, sent before.
        if status.is_success() || status == StatusCode::CONFLICT {
            return Ok(());
        }
        bail!("Doubleword refused the {kind} ({status}){}", why(&v))
    }
}

#[async_trait]
impl Doubleword for HttpDoubleword {
    async fn ensure_user(&self, github_id: i64, login: &str) -> Result<String> {
        let username = format!("cedar-gh-{github_id}");
        let body = json!({
            "username": username,
            "email": format!("gh-{github_id}@{}", self.email_domain),
            "display_name": format!("{login} (Cedar share)"),
            "roles": ["StandardUser"],
        });
        let (status, v) = self
            .send(
                self.http.post(format!("{}/users", self.base)).json(&body),
                "create user",
            )
            .await?;
        if status.is_success() {
            return v["id"]
                .as_str()
                .map(String::from)
                .ok_or_else(|| anyhow!("Doubleword created a user without an id"));
        }
        // Created by an earlier attempt that did not get as far as remembering it.
        let (s2, found) = self
            .send(
                self.http
                    .get(format!("{}/users", self.base))
                    .query(&[("search", username.as_str()), ("limit", "10")]),
                "find user",
            )
            .await?;
        if s2.is_success() {
            if let Some(id) = found["data"]
                .as_array()
                .and_then(|a| a.iter().find(|u| u["username"].as_str() == Some(&username)))
                .and_then(|u| u["id"].as_str())
            {
                return Ok(id.to_string());
            }
        }
        bail!("Doubleword refused to create a user ({status}){}", why(&v))
    }

    async fn create_key(&self, user_id: &str) -> Result<(String, String)> {
        let body = json!({ "name": "Cedar", "description": "Credit from the Cedar share program", "purpose": "realtime" });
        let (status, v) = self
            .send(
                self.http
                    .post(format!("{}/users/{user_id}/api-keys", self.base))
                    .json(&body),
                "create key",
            )
            .await?;
        if !status.is_success() {
            bail!("Doubleword refused to create a key ({status}){}", why(&v));
        }
        match (v["id"].as_str(), v["key"].as_str()) {
            (Some(id), Some(key)) => Ok((id.to_string(), key.to_string())),
            _ => bail!("Doubleword created a key without id or key"),
        }
    }

    async fn grant(&self, user_id: &str, cents: i64, source_id: &str) -> Result<()> {
        self.transaction(user_id, "admin_grant", cents, source_id)
            .await
    }

    async fn delete_key(&self, user_id: &str, key_id: &str) -> Result<()> {
        let (status, v) = self
            .send(
                self.http
                    .delete(format!("{}/users/{user_id}/api-keys/{key_id}", self.base)),
                "delete key",
            )
            .await?;
        if !status.is_success() && status != StatusCode::NOT_FOUND {
            bail!("Doubleword refused to delete the key ({status}){}", why(&v));
        }
        Ok(())
    }

    async fn reclaim(&self, user_id: &str, max_cents: i64, source_id: &str) -> Result<i64> {
        let (s2, v) = self
            .send(
                self.http
                    .get(format!("{}/transactions", self.base))
                    .query(&[("user_id", user_id), ("limit", "1")]),
                "read balance",
            )
            .await?;
        if !s2.is_success() {
            bail!("Doubleword refused to show the balance ({s2}){}", why(&v));
        }
        let b = &v["page_start_balance"];
        let balance = b
            .as_f64()
            .or_else(|| b.as_str().and_then(|s| s.parse().ok()))
            .unwrap_or(0.0);
        let left = ((balance * 100.0).floor() as i64).min(max_cents).max(0);
        if left > 0 {
            self.transaction(user_id, "admin_removal", left, source_id)
                .await?;
        }
        Ok(left)
    }

    async fn delete_user(&self, user_id: &str) -> Result<()> {
        let (status, v) = self
            .send(
                self.http.delete(format!("{}/users/{user_id}", self.base)),
                "delete user",
            )
            .await?;
        if !status.is_success() && status != StatusCode::NOT_FOUND {
            bail!(
                "Doubleword refused to delete the user ({status}){}",
                why(&v)
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn amounts_are_dollars() {
        assert_eq!(super::dollars(100), "1.00");
        assert_eq!(super::dollars(5), "0.05");
        assert_eq!(super::dollars(1250), "12.50");
    }

    #[test]
    fn refusals_say_why() {
        use serde_json::json;
        assert_eq!(
            super::why(&json!({"message": "Insufficient permissions"})),
            ": Insufficient permissions"
        );
        assert_eq!(super::why(&serde_json::Value::Null), "");
        assert_eq!(super::why(&json!({"code": 7})), ": {\"code\":7}");
    }
}
