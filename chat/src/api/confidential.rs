//! Whether the model's answers came from the attested confidential VM, for the badge beside the
//! message box (`static/confidential.js`).
//!
//! The model is reached through an attesting proxy, `pap serve`, which verifies the VM (its TDX
//! quote, the measured compose, and that the TLS channel is bound to the attested keyset) before
//! it relays anything, and afterwards audits each answer's receipt: its signature by the attested
//! keyset, and the hash of what went over the wire. Its control listener (`CHAT_CONFIDENTIAL_PROXY`)
//! lists those audits at `GET /receipts`; this route sums them up. A receipt that verified says
//! that answer came from the attested VM; one that failed, or a proxy that can't be reached, is
//! shown as such. Nothing here is the proxy's address, so the page learns none.

use super::Scoped;
use crate::error::AppError;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

/// How long to wait for the proxy's control listener, which is on this computer or beside it.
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

/// `{configured: false}` without a proxy; otherwise `{configured: true, reachable, state, checked,
/// verified, failed, pending, last_verified_at, latest}`. `state` is `verified` when every audited
/// receipt verified and at least one did, `failed` when any did not, `waiting` before the first
/// answer, and `unreachable` when the proxy didn't answer (the model calls then fail too, since
/// they go through it).
pub async fn get(Scoped(state): Scoped) -> Result<Json<Value>, AppError> {
    let Some(base) = state.cfg.confidential_proxy.clone() else {
        return Ok(Json(json!({ "configured": false })));
    };
    let resp = state.http.get(format!("{base}/receipts")).timeout(TIMEOUT).send().await;
    let receipts: Vec<Receipt> = match resp {
        Ok(r) if r.status().is_success() => match r.json().await {
            Ok(v) => v,
            Err(_) => return Ok(Json(unreachable())),
        },
        _ => return Ok(Json(unreachable())),
    };
    Ok(Json(summarize(&receipts)))
}

fn unreachable() -> Value {
    json!({ "configured": true, "reachable": false, "state": "unreachable" })
}

fn summarize(receipts: &[Receipt]) -> Value {
    let calls: Vec<&Receipt> = receipts.iter().filter(|r| r.path.starts_with("/v1/")).collect();
    let verified = calls.iter().filter(|r| r.verified == Some(true)).count();
    let failed = calls.iter().filter(|r| r.verified == Some(false)).count();
    let pending = calls.iter().filter(|r| r.verified.is_none()).count();
    let state = if failed > 0 {
        "failed"
    } else if verified > 0 {
        "verified"
    } else {
        "waiting"
    };
    let last_verified_at = calls.iter().filter(|r| r.verified == Some(true)).map(|r| r.at).max();
    let mut latest: Vec<&&Receipt> = calls.iter().collect();
    latest.sort_by(|a, b| b.at.cmp(&a.at));
    let latest: Vec<Value> = latest
        .into_iter()
        .take(LATEST)
        .map(|r| json!({ "receipt_id": r.receipt_id, "at": r.at, "verified": r.verified }))
        .collect();
    json!({
        "configured": true,
        "reachable": true,
        "state": state,
        "checked": verified + failed,
        "verified": verified,
        "failed": failed,
        "pending": pending,
        "last_verified_at": last_verified_at,
        "latest": latest,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(id: &str, path: &str, at: i64, verified: Option<bool>) -> Receipt {
        Receipt { receipt_id: id.into(), path: path.into(), at, verified }
    }

    #[test]
    fn all_verified() {
        let s = summarize(&[r("a", "/v1/chat/completions", 1, Some(true)), r("b", "/v1/chat/completions", 2, Some(true))]);
        assert_eq!(s["state"], "verified");
        assert_eq!(s["verified"], 2);
        assert_eq!(s["last_verified_at"], 2);
        assert_eq!(s["latest"][0]["receipt_id"], "b");
    }

    #[test]
    fn one_failure_fails() {
        let s = summarize(&[r("a", "/v1/chat/completions", 1, Some(true)), r("b", "/v1/chat/completions", 2, Some(false))]);
        assert_eq!(s["state"], "failed");
        assert_eq!(s["failed"], 1);
    }

    #[test]
    fn nothing_yet_waits_and_pending_is_not_verified() {
        assert_eq!(summarize(&[])["state"], "waiting");
        let s = summarize(&[r("a", "/v1/chat/completions", 1, None)]);
        assert_eq!(s["state"], "waiting");
        assert_eq!(s["pending"], 1);
    }

    #[test]
    fn other_paths_are_left_out() {
        let s = summarize(&[r("a", "/metrics", 1, Some(false))]);
        assert_eq!(s["state"], "waiting");
        assert_eq!(s["checked"], 0);
    }
}
