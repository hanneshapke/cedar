//! The Doubleword side: credit vouchers, issued and revoked with a platform key that was made
//! while the paying organization was selected. A voucher is a single-use code; whoever opens
//! `https://app.doubleword.ai/redeem#code=<code>` and claims it gets its credit in their own
//! Doubleword account. Nobody gets a Doubleword account or key from this service.
//!
//! - `POST /credit-vouchers` `{count, amount, description, expires_at}` →
//!   `{vouchers: [{id, code, …}]}`. The amount leaves the organization's balance at once, and
//!   the code is never shown again.
//! - `GET /credit-vouchers?status=open&limit=…` → `{data: [{id, amount, expires_at, status,
//!   description?, …}]}`. `open` is unclaimed; `redeemed` and `revoked` are the others.
//! - `DELETE /credit-vouchers/{id}`: revoke an open voucher; its amount goes back. 409: it was
//!   claimed already.
//!
//! An expired voucher stays open and keeps its amount reserved until it is revoked.

use crate::config::Config;
use anyhow::{bail, Context, Result};
use async_trait::async_trait;
use reqwest::StatusCode;
use serde_json::{json, Value};
use std::time::Duration;

/// How many open vouchers one listing asks for. A listing that comes back full is not taken
/// as the whole picture.
pub const LIST_LIMIT: usize = 1000;

#[derive(Debug, Clone, PartialEq)]
pub struct Issued {
    pub id: String,
    pub code: String,
}

/// What became of a request for a voucher.
#[derive(Debug, Clone, PartialEq)]
pub enum Issue {
    Issued(Issued),
    /// Doubleword said no (a 4xx): nothing was issued, nothing was paid.
    Refused(String),
    /// No clear answer (no connection, a timeout, a 5xx, an answer without a code): a voucher
    /// may or may not exist, and if it does it has been paid for.
    Unsure(String),
}

/// An open voucher as the listing shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Listed {
    pub id: String,
    pub cents: i64,
    pub expires_at: Option<i64>,
    /// `None` if the listing does not carry descriptions.
    pub description: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Revoked {
    /// Revoked now (or before): the amount is back on the organization's balance.
    Refunded,
    /// Somebody claimed it: the credit is theirs.
    Claimed,
    /// Doubleword does not know the id.
    Unknown,
}

#[async_trait]
pub trait Doubleword: Send + Sync {
    /// One voucher of `cents`, claimable until `expires_at` (a Unix time).
    async fn issue(&self, cents: i64, description: &str, expires_at: i64) -> Issue;
    async fn revoke(&self, id: &str) -> Result<Revoked>;
    /// The organization's open vouchers (the service's and any others), at most `LIST_LIMIT`.
    async fn list_open(&self) -> Result<Vec<Listed>>;
}

pub struct HttpDoubleword {
    http: reqwest::Client,
    base: String,
    key: String,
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

pub fn dollars(cents: i64) -> String {
    format!("{}.{:02}", cents / 100, cents % 100)
}

/// `"5.00"` or `5` or `5.0` as cents.
fn cents(v: &Value) -> Option<i64> {
    let n = v
        .as_f64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))?;
    Some((n * 100.0).round() as i64)
}

fn rfc3339(t: i64) -> String {
    chrono::DateTime::from_timestamp(t, 0)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn unix(v: &Value) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(v.as_str()?)
        .ok()
        .map(|t| t.timestamp())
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
}

/// Read the answer to `POST /credit-vouchers`.
pub fn parse_issued(status: StatusCode, v: &Value) -> Issue {
    if status.is_client_error() {
        return Issue::Refused(format!(
            "Doubleword refused to issue a voucher ({status}){}",
            why(v)
        ));
    }
    if !status.is_success() {
        return Issue::Unsure(format!(
            "Doubleword answered {status} to issuing a voucher{}",
            why(v)
        ));
    }
    let first = &v["vouchers"][0];
    match (first["id"].as_str(), first["code"].as_str()) {
        (Some(id), Some(code)) if !code.is_empty() => Issue::Issued(Issued {
            id: id.into(),
            code: code.into(),
        }),
        _ => Issue::Unsure("Doubleword issued a voucher but its answer has no id or code".into()),
    }
}

/// Read one page of `GET /credit-vouchers`.
pub fn parse_listed(v: &Value) -> Result<Vec<Listed>> {
    let Some(items) = v["data"].as_array() else {
        bail!("Doubleword's voucher list has no data")
    };
    items
        .iter()
        .map(|i| {
            Ok(Listed {
                id: i["id"]
                    .as_str()
                    .context("a listed voucher has no id")?
                    .to_string(),
                cents: cents(&i["amount"]).context("a listed voucher has no amount")?,
                expires_at: unix(&i["expires_at"]),
                description: i
                    .get("description")
                    .map(|d| d.as_str().unwrap_or_default().to_string()),
            })
        })
        .collect()
}

#[async_trait]
impl Doubleword for HttpDoubleword {
    async fn issue(&self, cents: i64, description: &str, expires_at: i64) -> Issue {
        let body = json!({
            "count": 1,
            "amount": dollars(cents),
            "description": description,
            "expires_at": rfc3339(expires_at),
        });
        match self
            .send(
                self.http
                    .post(format!("{}/credit-vouchers", self.base))
                    .json(&body),
                "issue a voucher",
            )
            .await
        {
            Ok((status, v)) => parse_issued(status, &v),
            Err(e) => Issue::Unsure(format!("{e:#}")),
        }
    }

    async fn revoke(&self, id: &str) -> Result<Revoked> {
        let (status, v) = self
            .send(
                self.http
                    .delete(format!("{}/credit-vouchers/{id}", self.base)),
                "revoke a voucher",
            )
            .await?;
        match status {
            s if s.is_success() => Ok(Revoked::Refunded),
            StatusCode::CONFLICT => Ok(Revoked::Claimed),
            StatusCode::NOT_FOUND => Ok(Revoked::Unknown),
            s => bail!("Doubleword refused to revoke a voucher ({s}){}", why(&v)),
        }
    }

    async fn list_open(&self) -> Result<Vec<Listed>> {
        let limit = LIST_LIMIT.to_string();
        let req = self
            .http
            .get(format!("{}/credit-vouchers", self.base))
            .query(&[("status", "open"), ("limit", limit.as_str())]);
        let (status, v) = self.send(req, "list vouchers").await?;
        if !status.is_success() {
            bail!("Doubleword refused to list vouchers ({status}){}", why(&v));
        }
        parse_listed(&v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_and_times() {
        assert_eq!(dollars(100), "1.00");
        assert_eq!(dollars(5), "0.05");
        assert_eq!(dollars(1250), "12.50");
        assert_eq!(cents(&json!("5.00")), Some(500));
        assert_eq!(cents(&json!(0.29)), Some(29));
        assert_eq!(rfc3339(1_800_000_000), "2027-01-15T08:00:00Z");
        assert_eq!(unix(&json!("2027-01-15T08:00:00Z")), Some(1_800_000_000));
        assert_eq!(
            unix(&json!("2027-01-15T08:00:00.000000+00:00")),
            Some(1_800_000_000)
        );
    }

    #[test]
    fn issuing_answers() {
        let ok = json!({ "vouchers": [{ "id": "v1", "code": "ABC", "amount": "1.00" }] });
        assert_eq!(
            parse_issued(StatusCode::CREATED, &ok),
            Issue::Issued(Issued {
                id: "v1".into(),
                code: "ABC".into()
            })
        );
        assert!(
            matches!(parse_issued(StatusCode::BAD_REQUEST, &json!({ "message": "too much" })), Issue::Refused(m) if m.ends_with(": too much"))
        );
        assert!(matches!(
            parse_issued(StatusCode::BAD_GATEWAY, &Value::Null),
            Issue::Unsure(_)
        ));
        assert!(matches!(
            parse_issued(StatusCode::OK, &json!({ "vouchers": [] })),
            Issue::Unsure(_)
        ));
    }

    #[test]
    fn listing() {
        let v = json!({ "data": [
            { "id": "v1", "code_prefix": "AB", "amount": "1.00", "expires_at": "2027-01-15T08:00:00Z", "status": "open", "description": "Thanks [cedar-share 7]" },
            { "id": "v2", "amount": "5.00", "expires_at": null, "status": "open" },
        ] });
        let l = parse_listed(&v).unwrap();
        assert_eq!(
            (l[0].cents, l[0].expires_at, l[0].description.as_deref()),
            (100, Some(1_800_000_000), Some("Thanks [cedar-share 7]"))
        );
        assert_eq!(
            (l[1].cents, l[1].expires_at, l[1].description.as_deref()),
            (500, None, None)
        );
        assert!(parse_listed(&json!({})).is_err());
    }

    #[test]
    fn refusals_say_why() {
        assert_eq!(
            why(&json!({"message": "Insufficient permissions"})),
            ": Insufficient permissions"
        );
        assert_eq!(why(&Value::Null), "");
        assert_eq!(why(&json!({"code": 7})), ": {\"code\":7}");
    }
}
