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
//! `ok` is false, and [`require_ok`] holds messages back, when the VM's verification failed or
//! its keyset expired, when an answer's receipt failed, or when either source can't be reached.
//! Nothing here is an address of pap's, so the page learns none.

use super::Scoped;
use super::AppState;
use crate::error::AppError;
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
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

/// `{configured: false}` without pap; otherwise `{configured: true, ok, state, vm, receipts}`.
/// `state` is `verified`, `waiting` (nothing known yet that would fail it: no VM status source
/// and no answer audited), `failed` or `unreachable`; `vm` is pap's verification of the VM (`null`
/// without a status source) and `receipts` the audits of the answers.
pub async fn get(Scoped(state): Scoped) -> Result<Json<Value>, AppError> {
    Ok(Json(status(&state).await))
}

/// Holds a message back unless the model's VM is known to be attested and no answer's receipt
/// failed. Nothing is held back without `CHAT_CONFIDENTIAL_PROXY`.
pub async fn require_ok(state: &AppState) -> Result<(), AppError> {
    let s = status(state).await;
    if s["configured"] != true || s["ok"] == true {
        return Ok(());
    }
    let why = s["reason"].as_str().unwrap_or("the confidential model can't be verified").to_string();
    Err(AppError::Upstream {
        status: StatusCode::SERVICE_UNAVAILABLE,
        code: "confidential_unverified".into(),
        message: format!("Not sent: {why}."),
    })
}

async fn status(state: &AppState) -> Value {
    let Some(proxy) = state.cfg.confidential_proxy.clone() else {
        return json!({ "configured": false });
    };
    let receipts = fetch::<Vec<Receipt>>(state, &format!("{proxy}/receipts")).await;
    let vm = match &state.cfg.confidential_status {
        None => None,
        Some(s) => Some(fetch::<Attestation>(state, &format!("{s}/attestation")).await),
    };
    summarize(receipts, vm, chrono::Utc::now().timestamp())
}

async fn fetch<T: serde::de::DeserializeOwned>(state: &AppState, url: &str) -> Option<T> {
    let r = state.http.get(url).timeout(TIMEOUT).send().await.ok()?;
    if !r.status().is_success() {
        return None;
    }
    r.json().await.ok()
}

/// `receipts`: `None` when pap didn't answer. `vm`: `None` without a status source, `Some(None)`
/// when it didn't answer.
fn summarize(receipts: Option<Vec<Receipt>>, vm: Option<Option<Attestation>>, now: i64) -> Value {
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
            let failed = calls.iter().filter(|r| r.verified == Some(false)).count();
            let pending = calls.iter().filter(|r| r.verified.is_none()).count();
            if failed > 0 {
                problems.push("an answer's receipt did not verify");
            }
            let mut latest: Vec<&&Receipt> = calls.iter().collect();
            latest.sort_by_key(|r| std::cmp::Reverse(r.at));
            json!({
                "reachable": true,
                "checked": verified + failed,
                "verified": verified,
                "failed": failed,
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
        let s = summarize(Some(vec![r("a", "/v1/chat/completions", 1, Some(true)), r("b", "/v1/chat/completions", 2, Some(true))]), vm(true, NOW + 60), NOW);
        assert_eq!(s["state"], "verified");
        assert_eq!(s["ok"], true);
        assert_eq!(s["receipts"]["latest"][0]["receipt_id"], "b");
    }

    #[test]
    fn verified_vm_before_any_answer_lets_messages_through() {
        let s = summarize(Some(vec![]), vm(true, NOW + 60), NOW);
        assert_eq!(s["state"], "verified");
        assert_eq!(s["ok"], true);
    }

    #[test]
    fn no_status_source_and_no_answer_waits_but_does_not_block() {
        let s = summarize(Some(vec![]), None, NOW);
        assert_eq!(s["state"], "waiting");
        assert_eq!(s["ok"], true);
        assert!(s["vm"].is_null());
    }

    #[test]
    fn a_failed_receipt_blocks() {
        let s = summarize(Some(vec![r("a", "/v1/chat/completions", 1, Some(true)), r("b", "/v1/chat/completions", 2, Some(false))]), vm(true, NOW + 60), NOW);
        assert_eq!(s["state"], "failed");
        assert_eq!(s["ok"], false);
    }

    #[test]
    fn an_unverified_or_expired_vm_blocks() {
        assert_eq!(summarize(Some(vec![]), vm(false, NOW + 60), NOW)["ok"], false);
        let s = summarize(Some(vec![]), vm(true, NOW - 1), NOW);
        assert_eq!(s["ok"], false);
        assert_eq!(s["vm"]["expired"], true);
    }

    #[test]
    fn unreachable_sources_block() {
        assert_eq!(summarize(None, vm(true, NOW + 60), NOW)["state"], "unreachable");
        let s = summarize(Some(vec![]), Some(None), NOW);
        assert_eq!(s["state"], "unreachable");
        assert_eq!(s["ok"], false);
    }

    #[test]
    fn pending_and_other_paths_do_not_count() {
        let s = summarize(Some(vec![r("a", "/v1/chat/completions", 1, None), r("m", "/metrics", 1, Some(false))]), None, NOW);
        assert_eq!(s["state"], "waiting");
        assert_eq!(s["receipts"]["pending"], 1);
        assert_eq!(s["receipts"]["checked"], 0);
    }
}
