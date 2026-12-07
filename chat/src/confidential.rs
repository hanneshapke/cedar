//! Whether the model runs in the attested confidential VM: for the badge beside the message box
//! (`static/confidential.js`), and to hold messages back while it can't be said.
//!
//! The model is reached through an attesting proxy, `pap serve`. Two things it does are read here:
//!
//! - **Before anything is sent**, pap verifies the VM: its TDX quote, the measured compose, and
//!   that the TLS channel is bound to the attested keyset. It does so at start and again when the
//!   VM presents a new keyset. pap 0.12.2 reports this only in its event log, so it is read from
//!   a status source that serves pap's latest verification (`CHAT_CONFIDENTIAL_STATUS`,
//!   `GET /attestation`); without one, this part is unknown.
//! - **After each answer**, pap audits its receipt: the signature by the attested keyset, and the
//!   hash of what went over the wire. Its control listener (`CHAT_CONFIDENTIAL_PROXY`) lists
//!   those audits at `GET /receipts`.
//!
//! `ok` is false, and [`Gate::require_ok`] holds back everything that would make cedar use the
//! model (see [`crate::cedar::CedarClient`]), when the VM's verification failed or its keyset
//! expired, when an answer's receipt failed, or when either source can't be reached. A failed
//! receipt counts until whoever manages the models acknowledges it ([`Gate::acknowledge`]); one
//! that fails after that turns it red again. The acknowledgement is kept in memory only, so a
//! restart counts every failure again. Nothing here is an address of pap's, so the page learns
//! none.

use crate::config::Config;
use crate::error::AppError;
use axum::http::StatusCode;
use serde::Deserialize;
use std::sync::Mutex;
use serde_json::{json, Value};

/// How long to wait for pap and the status source, which are on this computer or beside it.
const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);
/// How many of the latest audits the page is shown.
const LATEST: usize = 5;

#[derive(Debug, Deserialize)]
struct Receipt {
    receipt_id: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    at: i64,
    /// `None` while the audit is still to come.
    verified: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct Check {
    id: Option<String>,
    status: Option<String>,
    title: Option<String>,
}

/// pap's latest verification of the VM, as the status source serves it.
#[derive(Debug, Deserialize)]
struct Attestation {
    #[serde(default)]
    available: bool,
    #[serde(default)]
    verified: bool,
    seen_at: Option<String>,
    #[serde(default)]
    checks: Vec<Check>,
    tee_type: Option<String>,
    #[serde(default)]
    accepted_composes: Vec<String>,
    tls_spki: Option<String>,
    keyset_not_after: Option<i64>,
}

/// pap's two checks, as cedar-chat reads them; one per server, shared by every user's requests.
#[derive(Debug)]
pub struct Gate {
    proxy: String,
    status: Option<String>,
    http: reqwest::Client,
    /// Failed receipts audited at or before this time (pap's `at`, Unix seconds) no longer
    /// count: someone acknowledged them.
    acknowledged_through: Mutex<Option<i64>>,
}

impl Gate {
    /// The gate `cfg` asks for: `None` without `CHAT_CONFIDENTIAL_PROXY`.
    pub fn from_config(cfg: &Config) -> anyhow::Result<Option<Self>> {
        let Some(proxy) = cfg.confidential_proxy.clone() else { return Ok(None) };
        let http = reqwest::Client::builder().connect_timeout(TIMEOUT).build()?;
        Ok(Some(Self { proxy, status: cfg.confidential_status.clone(), http, acknowledged_through: Mutex::new(None) }))
    }

    /// `{configured: true, ok, state, reason, vm, receipts}`. `state` is `verified`, `waiting`
    /// (nothing known yet that would fail it: no VM status source and no answer audited),
    /// `failed` or `unreachable`; `vm` is pap's verification of the VM (`null` without a status
    /// source) and `receipts` the audits of the answers.
    pub async fn status(&self) -> Value {
        let receipts = self.fetch::<Vec<Receipt>>(&format!("{}/receipts", self.proxy)).await;
        let vm = match &self.status {
            None => None,
            Some(s) => Some(self.fetch::<Attestation>(&format!("{s}/attestation")).await),
        };
        let ack = *self.acknowledged_through.lock().unwrap();
        summarize(receipts, vm, ack, chrono::Utc::now().timestamp())
    }

    /// Holds back anything that would make cedar use the model unless the model's VM is known to
    /// be attested and no answer's receipt failed.
    pub async fn require_ok(&self) -> Result<(), AppError> {
        let s = self.status().await;
        if s["ok"] == true {
            return Ok(());
        }
        let why = s["reason"].as_str().unwrap_or("the confidential model can't be verified").to_string();
        Err(AppError::Upstream {
            status: StatusCode::SERVICE_UNAVAILABLE,
            code: "confidential_unverified".into(),
            message: format!("Not sent: {why}."),
        })
    }

    /// Stops counting the receipts that failed so far; a later failure counts again. Returns the
    /// status after it.
    pub async fn acknowledge(&self) -> Value {
        if let Some(receipts) = self.fetch::<Vec<Receipt>>(&format!("{}/receipts", self.proxy)).await {
            let latest = receipts.iter().filter(|r| r.verified == Some(false)).map(|r| r.at).max();
            if let Some(at) = latest {
                let mut ack = self.acknowledged_through.lock().unwrap();
                *ack = Some(ack.map_or(at, |a| a.max(at)));
            }
        }
        self.status().await
    }

    async fn fetch<T: serde::de::DeserializeOwned>(&self, url: &str) -> Option<T> {
        let r = self.http.get(url).timeout(TIMEOUT).send().await.ok()?;
        if !r.status().is_success() {
            return None;
        }
        r.json().await.ok()
    }
}

/// `receipts`: `None` when pap didn't answer. `vm`: `None` without a status source, `Some(None)`
/// when it didn't answer.
/// `ack`: failed receipts audited at or before it are acknowledged and don't count.
fn summarize(receipts: Option<Vec<Receipt>>, vm: Option<Option<Attestation>>, ack: Option<i64>, now: i64) -> Value {
    let mut problems: Vec<&str> = Vec::new();
    let mut unreachable = false;

    let vm_json = match &vm {
        None => Value::Null,
        Some(None) => {
            unreachable = true;
            problems.push("pap's check of the VM can't be read");
            json!({ "available": false })
        }
        Some(Some(a)) => {
            let expired = a.keyset_not_after.is_some_and(|t| t <= now);
            if !a.available {
                problems.push("pap hasn't verified the VM");
            } else if !a.verified {
                problems.push("pap's verification of the VM failed");
            } else if expired {
                problems.push("the VM's attested keyset has expired");
            }
            json!({
                "available": a.available,
                "verified": a.available && a.verified && !expired,
                "expired": expired,
                "seen_at": a.seen_at,
                "tee_type": a.tee_type,
                "compose": a.accepted_composes.first(),
                "tls_spki": a.tls_spki,
                "keyset_not_after": a.keyset_not_after,
                "checks": a.checks.iter().map(|c| json!({ "id": c.id, "status": c.status, "title": c.title })).collect::<Vec<_>>(),
            })
        }
    };

    let receipts_json = match &receipts {
        None => {
            unreachable = true;
            problems.push("pap can't be reached");
            json!({ "reachable": false })
        }
        Some(all) => {
            let calls: Vec<&Receipt> = all.iter().filter(|r| r.path.starts_with("/v1/")).collect();
            let verified = calls.iter().filter(|r| r.verified == Some(true)).count();
            let failed_all: Vec<&&Receipt> = calls.iter().filter(|r| r.verified == Some(false)).collect();
            let failed = failed_all.iter().filter(|r| ack.is_none_or(|a| r.at > a)).count();
            let acknowledged = failed_all.len() - failed;
            let pending = calls.iter().filter(|r| r.verified.is_none()).count();
            if failed > 0 {
                problems.push("an answer's receipt did not verify");
            }
            let mut latest: Vec<&&Receipt> = calls.iter().collect();
            latest.sort_by_key(|r| std::cmp::Reverse(r.at));
            json!({
                "reachable": true,
                "checked": verified + failed_all.len(),
                "verified": verified,
                "failed": failed,
                "acknowledged": acknowledged,
                "acknowledged_through": ack,
                "pending": pending,
                "last_verified_at": calls.iter().filter(|r| r.verified == Some(true)).map(|r| r.at).max(),
                "latest": latest.into_iter().take(LATEST)
                    .map(|r| json!({ "receipt_id": r.receipt_id, "at": r.at, "verified": r.verified }))
                    .collect::<Vec<_>>(),
            })
        }
    };

    let vm_verified = vm_json["verified"] == true;
    let any_verified = receipts_json["verified"].as_u64().unwrap_or(0) > 0;
    let state = if unreachable {
        "unreachable"
    } else if !problems.is_empty() {
        "failed"
    } else if vm_verified || any_verified {
        "verified"
    } else {
        "waiting"
    };
    json!({
        "configured": true,
        "ok": problems.is_empty(),
        "state": state,
        "reason": problems.first(),
        "vm": vm_json,
        "receipts": receipts_json,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_000_000;

    fn r(id: &str, path: &str, at: i64, verified: Option<bool>) -> Receipt {
        Receipt { receipt_id: id.into(), path: path.into(), at, verified }
    }

    fn vm(verified: bool, not_after: i64) -> Option<Option<Attestation>> {
        Some(Some(Attestation {
            available: true,
            verified,
            seen_at: None,
            checks: vec![],
            tee_type: Some("tdx".into()),
            accepted_composes: vec!["abc".into()],
            tls_spki: None,
            keyset_not_after: Some(not_after),
        }))
    }

    #[test]
    fn verified_vm_and_receipts() {
        let s = summarize(Some(vec![r("a", "/v1/chat/completions", 1, Some(true)), r("b", "/v1/chat/completions", 2, Some(true))]), vm(true, NOW + 60), None, NOW);
        assert_eq!(s["state"], "verified");
        assert_eq!(s["ok"], true);
        assert_eq!(s["receipts"]["latest"][0]["receipt_id"], "b");
    }

    #[test]
    fn verified_vm_before_any_answer_lets_messages_through() {
        let s = summarize(Some(vec![]), vm(true, NOW + 60), None, NOW);
        assert_eq!(s["state"], "verified");
        assert_eq!(s["ok"], true);
    }

    #[test]
    fn no_status_source_and_no_answer_waits_but_does_not_block() {
        let s = summarize(Some(vec![]), None, None, NOW);
        assert_eq!(s["state"], "waiting");
        assert_eq!(s["ok"], true);
        assert!(s["vm"].is_null());
    }

    #[test]
    fn a_failed_receipt_blocks() {
        let s = summarize(Some(vec![r("a", "/v1/chat/completions", 1, Some(true)), r("b", "/v1/chat/completions", 2, Some(false))]), vm(true, NOW + 60), None, NOW);
        assert_eq!(s["state"], "failed");
        assert_eq!(s["ok"], false);
    }

    #[test]
    fn an_unverified_or_expired_vm_blocks() {
        assert_eq!(summarize(Some(vec![]), vm(false, NOW + 60), None, NOW)["ok"], false);
        let s = summarize(Some(vec![]), vm(true, NOW - 1), None, NOW);
        assert_eq!(s["ok"], false);
        assert_eq!(s["vm"]["expired"], true);
    }

    #[test]
    fn an_acknowledged_failure_stops_counting_until_a_new_one() {
        let receipts = || vec![r("a", "/v1/chat/completions", 1, Some(true)), r("b", "/v1/chat/completions", 2, Some(false))];
        let s = summarize(Some(receipts()), vm(true, NOW + 60), Some(2), NOW);
        assert_eq!(s["ok"], true);
        assert_eq!(s["receipts"]["acknowledged"], 1);
        let mut later = receipts();
        later.push(r("c", "/v1/chat/completions", 3, Some(false)));
        let s = summarize(Some(later), vm(true, NOW + 60), Some(2), NOW);
        assert_eq!(s["ok"], false);
        assert_eq!(s["receipts"]["failed"], 1);
    }

    #[test]
    fn unreachable_sources_block() {
        assert_eq!(summarize(None, vm(true, NOW + 60), None, NOW)["state"], "unreachable");
        let s = summarize(Some(vec![]), Some(None), None, NOW);
        assert_eq!(s["state"], "unreachable");
        assert_eq!(s["ok"], false);
    }

    #[test]
    fn pending_and_other_paths_do_not_count() {
        let s = summarize(Some(vec![r("a", "/v1/chat/completions", 1, None), r("m", "/metrics", 1, Some(false))]), None, None, NOW);
        assert_eq!(s["state"], "waiting");
        assert_eq!(s["receipts"]["pending"], 1);
        assert_eq!(s["receipts"]["checked"], 0);
    }
}
