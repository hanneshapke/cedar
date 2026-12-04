//! Checking a gateway's signed receipt for one exchange (spec §9.3).
//!
//! The receipt is the gateway's signed statement of the exact request bytes it received, the
//! exact response bytes it returned, and the verified upstream session that served the model.
//! cedar accepts a response only when the receipt is signed by a receipt key of the keyset it
//! verified, names that keyset, matches the bytes cedar sent and received, and records verified
//! serving that was required.

use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde_json::Value;

use super::verify::Verified;
use super::AttestationError;

/// What a verified receipt says about the exchange.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReceiptFacts {
    pub receipt_id: String,
    /// The attested upstream session that served the model (spec §8).
    pub session_id: String,
    /// The upstream model that served the request.
    pub upstream_model: Option<String>,
    /// The request was rewritten before forwarding (the gateway consumes the `provider` field).
    pub rewritten: bool,
    pub served_at: u64,
}

fn fail(message: impl Into<String>) -> AttestationError {
    AttestationError::new("receipt", message)
}

fn sha256_field(bytes: &[u8]) -> String {
    aci_protocol::digest::sha256_hex(bytes)
}

/// Check `receipt` for the exchange of `sent` and `received` bytes, under the keyset `verified`
/// established.
pub fn check(
    receipt: &Value,
    verified: &Verified,
    sent: &[u8],
    received: &[u8],
) -> Result<ReceiptFacts, AttestationError> {
    let text = |name: &str| receipt.get(name).and_then(Value::as_str);
    if text("api_version") != Some("aci/1") {
        return Err(fail(format!(
            "unsupported receipt version {:?}",
            receipt.get("api_version")
        )));
    }
    if text("workload_keyset_digest") != Some(verified.keyset_digest.as_str()) {
        return Err(fail(
            "the receipt names another keyset than the one verified",
        ));
    }
    let served_at = receipt
        .get("served_at")
        .and_then(Value::as_u64)
        .ok_or_else(|| fail("no served_at"))?;
    if served_at >= verified.keyset.not_after {
        return Err(fail("the receipt was served after its keyset expired"));
    }

    // §9.3(1): the signature, under the receipt key the receipt names, from the verified keyset.
    let key_id = text("key_id").ok_or_else(|| fail("no key_id"))?;
    let key = verified
        .keyset
        .receipt_signing_keys
        .iter()
        .find(|k| k.key_id == key_id)
        .ok_or_else(|| {
            fail(format!(
                "the receipt is signed with {key_id:?}, which the verified keyset does not list"
            ))
        })?;
    if key.algo != "ed25519" {
        return Err(fail(format!(
            "unsupported receipt signature algorithm {:?}",
            key.algo
        )));
    }
    let public: [u8; 32] = hex::decode(&key.public_key_hex)
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| fail("the receipt key is not 32 bytes of hex"))?;
    let public =
        VerifyingKey::from_bytes(&public).map_err(|e| fail(format!("invalid receipt key: {e}")))?;
    let signature: [u8; 64] = text("signature")
        .and_then(|s| hex::decode(s).ok())
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| fail("the signature is not 64 bytes of hex"))?;
    let signed =
        aci_protocol::receipt::receipt_signing_input(receipt).map_err(|e| fail(e.to_string()))?;
    public
        .verify(&signed, &Signature::from_bytes(&signature))
        .map_err(|_| fail("the receipt's signature does not verify"))?;

    // §9.3(3–4) and §7.4: the events.
    let events = receipt
        .get("event_log")
        .and_then(Value::as_array)
        .ok_or_else(|| fail("no event_log"))?;
    fn of_type<'a>(events: &'a [Value], t: &'a str) -> impl Iterator<Item = &'a Value> {
        events
            .iter()
            .filter(move |e| e.get("type").and_then(Value::as_str) == Some(t))
    }
    if events
        .first()
        .and_then(|e| e.get("type"))
        .and_then(Value::as_str)
        != Some("request.received")
    {
        return Err(fail("the first event is not request.received"));
    }
    let one = |t: &'static str| -> Result<&Value, AttestationError> {
        let mut found = of_type(events, t);
        match (found.next(), found.next()) {
            (Some(e), None) => Ok(e),
            (None, _) => Err(fail(format!("no {t} event"))),
            _ => Err(fail(format!("more than one {t} event"))),
        }
    };
    let hash = |e: &Value| {
        e.get("body_hash")
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    let received_hash = hash(one("request.received")?);
    if received_hash.as_deref() != Some(sha256_field(sent).as_str()) {
        return Err(fail(
            "the request the gateway received is not the request cedar sent",
        ));
    }
    if hash(one("response.returned")?).as_deref() != Some(sha256_field(received).as_str()) {
        return Err(fail(
            "the response the gateway returned is not the response cedar received",
        ));
    }
    let forwarded = hash(one("request.forwarded")?);

    // §9.3(5): verified serving, required, citing a session.
    let upstream = one("upstream.verified")?;
    if upstream.get("result").and_then(Value::as_str) != Some("verified") {
        let reason = upstream
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("no reason given");
        return Err(fail(format!(
            "the gateway could not verify the upstream that served the model: {reason}"
        )));
    }
    if upstream.get("required").and_then(Value::as_bool) != Some(true) {
        return Err(fail("verified serving was not required for this request"));
    }
    let session_id = upstream
        .get("session_id")
        .and_then(Value::as_str)
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| fail("the verified upstream cites no session"))?;

    Ok(ReceiptFacts {
        receipt_id: text("receipt_id").unwrap_or_default().to_string(),
        session_id: session_id.to_string(),
        upstream_model: upstream
            .get("model_id")
            .and_then(Value::as_str)
            .map(str::to_string),
        rewritten: forwarded != received_hash,
        served_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use aci_protocol::types::{KeyedPublicKey, WorkloadKeyset};
    use ed25519_dalek::{Signer, SigningKey};

    /// The spec's test vector 4 (spec/test-vectors.md): the receipt key is the Ed25519 seed
    /// 32 × 0x02, the keyset digest `sha256:53a5…`.
    const REQUEST: &[u8] = br#"{"messages":[{"content":"hi","role":"user"}],"model":"demo-model"}"#;
    const RESPONSE: &[u8] = br#"{"choices":[],"id":"chatcmpl-123"}"#;
    const DIGEST: &str = "sha256:53a5cd44b30dcc51999754c719f2628a041f174ecbf9662a6f8e898a10cd9371";
    const SIGNED: &str = r#"{"api_version":"aci/1","chat_id":"chatcmpl-123","endpoint":"/v1/chat/completions","event_log":[{"body_hash":"sha256:94d809bf47380d8a2eab0eb6e126d4dda9364b0b4725cdf7ead52dd70b2aa87b","type":"request.received"},{"body_hash":"sha256:94d809bf47380d8a2eab0eb6e126d4dda9364b0b4725cdf7ead52dd70b2aa87b","type":"request.forwarded"},{"model_id":"demo-model","required":true,"result":"verified","session_id":"95ad1cb4dd25445808c2e9d116caf420b05703730b506395e8fc1ca6faeae28f","type":"upstream.verified"},{"body_hash":"sha256:dedfffe5b14d031b8e2c01996d021a15293cb7c63b56be7e4be9e89b6f0a5f61","type":"response.returned"}],"key_id":"receipt-1","method":"POST","model":"demo-model","receipt_id":"rcpt-0001","served_at":1750000000,"signature":"d5b005e093bde3b577faf270b7184b09e169cacb0ecb206b103bd2581f997db03da616175454b063323a23ac1dc68f1ce506c2a6eba8aa0561d5e724f0b80c03","workload_keyset_digest":"sha256:53a5cd44b30dcc51999754c719f2628a041f174ecbf9662a6f8e898a10cd9371"}"#;

    fn verified() -> Verified {
        Verified {
            origin: "https://api.example.com".into(),
            host: "api.example.com".into(),
            keyset_digest: DIGEST.into(),
            keyset: WorkloadKeyset {
                subject: None,
                not_after: 1_800_000_000,
                receipt_signing_keys: vec![KeyedPublicKey {
                    key_id: "receipt-1".into(),
                    algo: "ed25519".into(),
                    public_key_hex:
                        "8139770ea87d175f56a35466c34c7ecccb8d8a91b4ee37a25df60f5b8fc9b394".into(),
                }],
                e2ee_public_keys: vec![],
                tls_public_keys: vec![],
            },
            tls_pins: vec![],
            compose_hash: String::new(),
            app_id: String::new(),
            tcb_status: "UpToDate".into(),
            expires_at: 1_800_000_000,
            checked_at: 0,
            source: String::new(),
        }
    }

    /// The vector receipt with `edit` applied and signed again with the vector's key.
    fn resigned(edit: impl FnOnce(&mut Value)) -> Value {
        let mut doc: Value = serde_json::from_str(SIGNED).unwrap();
        edit(&mut doc);
        let input = aci_protocol::receipt::receipt_signing_input(&doc).unwrap();
        doc["signature"] =
            hex::encode(SigningKey::from_bytes(&[2; 32]).sign(&input).to_bytes()).into();
        doc
    }

    #[test]
    fn the_spec_vector_receipt_verifies() {
        let doc: Value = serde_json::from_str(SIGNED).unwrap();
        let facts = check(&doc, &verified(), REQUEST, RESPONSE).unwrap();
        assert_eq!(
            facts.session_id,
            "95ad1cb4dd25445808c2e9d116caf420b05703730b506395e8fc1ca6faeae28f"
        );
        assert_eq!(facts.upstream_model.as_deref(), Some("demo-model"));
        assert!(!facts.rewritten);
        // Any encoding of the same document verifies: the signature covers its JCS form.
        let pretty: Value =
            serde_json::from_str(&serde_json::to_string_pretty(&doc).unwrap()).unwrap();
        assert!(check(&pretty, &verified(), REQUEST, RESPONSE).is_ok());
    }

    #[test]
    fn a_receipt_that_does_not_match_the_exchange_is_refused() {
        let doc: Value = serde_json::from_str(SIGNED).unwrap();
        let v = verified();
        let reason = |r: Result<ReceiptFacts, AttestationError>| r.unwrap_err().message;

        assert!(reason(check(&doc, &v, b"{}", RESPONSE)).contains("request"));
        assert!(reason(check(&doc, &v, REQUEST, b"{}")).contains("response"));

        let mut edited = doc.clone();
        edited["model"] = "other-model".into();
        assert!(reason(check(&edited, &v, REQUEST, RESPONSE)).contains("signature"));

        let mut other = v.clone();
        other.keyset_digest = format!("sha256:{}", "00".repeat(32));
        assert!(reason(check(&doc, &other, REQUEST, RESPONSE)).contains("another keyset"));

        let mut other = v.clone();
        other.keyset.receipt_signing_keys[0].key_id = "receipt-2".into();
        assert!(reason(check(&doc, &other, REQUEST, RESPONSE)).contains("does not list"));

        let mut other = v.clone();
        other.keyset.not_after = 1_750_000_000;
        assert!(reason(check(&doc, &other, REQUEST, RESPONSE)).contains("expired"));
    }

    #[test]
    fn unverified_or_unrequired_serving_is_refused_even_when_signed() {
        let v = verified();
        let failed = resigned(|d| {
            d["event_log"][2] = serde_json::json!({"type": "upstream.verified", "result": "failed", "required": true, "model_id": "demo-model", "reason": "quote expired"});
        });
        assert!(check(&failed, &v, REQUEST, RESPONSE)
            .unwrap_err()
            .message
            .contains("quote expired"));
        let best_effort = resigned(|d| d["event_log"][2]["required"] = false.into());
        assert!(check(&best_effort, &v, REQUEST, RESPONSE)
            .unwrap_err()
            .message
            .contains("not required"));
        let no_forward = resigned(|d| {
            d["event_log"].as_array_mut().unwrap().remove(1);
        });
        assert!(check(&no_forward, &v, REQUEST, RESPONSE)
            .unwrap_err()
            .message
            .contains("request.forwarded"));
        let rewritten = resigned(|d| {
            d["event_log"][1]["body_hash"] = format!("sha256:{}", "ab".repeat(32)).into()
        });
        assert!(check(&rewritten, &v, REQUEST, RESPONSE).unwrap().rewritten);
    }
}
