//! The model client for an attested gateway: verify, send over the pinned channel, check the
//! receipt. See the module documentation in `aci/mod.rs`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use serde_json::{json, Value};

use super::policy::{self, ServicePolicy};
use super::tls::{self, Pins};
use super::verify::{self, Verified};
use super::{receipt, AttestationError};
use crate::llm::{build_request, parse_response, ApiError, LlmClient, LlmResponse, MessageRequest};

/// Re-verify this long before the keyset's `not_after`, so no request goes out on a keyset that
/// expires while it is in flight.
const EXPIRY_MARGIN_SECS: u64 = 300;
const MAX_ATTEMPTS: u32 = 4;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(300);

/// One gateway origin's verification, shared by every model entry served there, so a run that
/// uses a small and a large model verifies the gateway once.
struct Gateway {
    origin: String,
    policy: Result<ServicePolicy, AttestationError>,
    pins: Arc<Pins>,
    report_http: reqwest::Client,
    http: reqwest::Client,
    verified: tokio::sync::Mutex<Option<Arc<Verified>>>,
    /// A response named another keyset: verify again before the next request.
    stale: AtomicBool,
}

impl Gateway {
    fn for_origin(origin: &str, base_url: &str) -> Result<Arc<Gateway>> {
        static GATEWAYS: Mutex<Option<HashMap<String, Arc<Gateway>>>> = Mutex::new(None);
        let mut all = GATEWAYS.lock().unwrap();
        let all = all.get_or_insert_with(HashMap::new);
        if let Some(gateway) = all.get(origin) {
            return Ok(gateway.clone());
        }
        let pins = Arc::new(Pins::default());
        let gateway = Arc::new(Gateway {
            origin: origin.to_string(),
            policy: policy::for_base_url(base_url),
            report_http: tls::report_client(pins.clone())
                .context("building the attestation client")?,
            http: tls::pinned_client(pins.clone(), REQUEST_TIMEOUT)
                .context("building the pinned client")?,
            pins,
            verified: tokio::sync::Mutex::new(None),
            stale: AtomicBool::new(false),
        });
        all.insert(origin.to_string(), gateway.clone());
        Ok(gateway)
    }

    /// The current verification, verifying first when there is none, it is about to expire, or
    /// a response named another keyset. A failed verification unpins the host, so nothing is
    /// sent until one passes.
    async fn verified(&self) -> Result<Arc<Verified>, AttestationError> {
        let mut current = self.verified.lock().await;
        let fresh = current.as_ref().filter(|v| {
            !self.stale.load(Ordering::SeqCst)
                && verify::now_secs() + EXPIRY_MARGIN_SECS < v.expires_at
        });
        if let Some(v) = fresh {
            return Ok(v.clone());
        }
        let host = reqwest::Url::parse(&self.origin)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default();
        let outcome = match &self.policy {
            Ok(policy) => verify::fetch_and_verify(&self.report_http, &self.origin, policy).await,
            Err(e) => Err(e.clone()),
        };
        match outcome {
            Ok(v) => {
                self.pins.pin(&v.host, &v.tls_pins);
                self.stale.store(false, Ordering::SeqCst);
                tracing::info!(
                    origin = %self.origin, compose = %v.compose_hash, tcb = %v.tcb_status, until = v.expires_at,
                    "attested gateway verified"
                );
                let v = Arc::new(v);
                *current = Some(v.clone());
                Ok(v)
            }
            Err(e) => {
                self.pins.unpin(&host);
                *current = None;
                tracing::warn!(origin = %self.origin, error = %e, "attested gateway did not verify; nothing is sent");
                Err(e)
            }
        }
    }

    fn mark_stale(&self) {
        self.stale.store(true, Ordering::SeqCst);
    }

    /// Install a verification as if `verified()` had produced it (tests only: the local gateway
    /// can't produce a TDX quote).
    #[cfg(test)]
    async fn install(&self, v: Verified) {
        self.pins.pin(&v.host, &v.tls_pins);
        *self.verified.lock().await = Some(Arc::new(v));
        self.stale.store(false, Ordering::SeqCst);
    }
}

/// A model behind an ACI gateway (`ModelEntry::attestation == "aci"`).
pub struct AciClient {
    base_url: String,
    api_key: Option<String>,
    gateway: Arc<Gateway>,
}

impl AciClient {
    /// `base_url` with its version prefix, e.g. `https://api.redpill.ai/v1`. A base URL without
    /// a policy still builds: every call then fails with the policy's reason.
    pub fn new(base_url: String, api_key: Option<String>) -> Result<Self> {
        let url = reqwest::Url::parse(&base_url)
            .with_context(|| format!("invalid base URL {base_url:?}"))?;
        let origin = url.origin().ascii_serialization();
        let gateway = Gateway::for_origin(&origin, &base_url)?;
        Ok(Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key,
            gateway,
        })
    }

    /// Verify the gateway now (or return the current verification): for a readiness check and
    /// the `model.attested` event.
    pub async fn verification(&self) -> Result<Arc<Verified>, AttestationError> {
        self.gateway.verified().await
    }

    fn post(&self, url: &str, body: &[u8]) -> reqwest::RequestBuilder {
        let request = self
            .gateway
            .http
            .post(url)
            .header("content-type", "application/json")
            .body(body.to_vec());
        match &self.api_key {
            Some(key) => request.bearer_auth(key),
            None => request,
        }
    }

    async fn fetch_receipt(&self, id: &str) -> Result<Value, AttestationError> {
        let fail = |m: String| AttestationError::new("receipt", m);
        let url = format!("{}/v1/aci/receipts/{}", self.gateway.origin, urlencode(id));
        let mut request = self.gateway.http.get(&url);
        if let Some(key) = &self.api_key {
            request = request.bearer_auth(key);
        }
        let response = request
            .send()
            .await
            .map_err(|e| fail(format!("could not fetch the receipt: {e}")))?;
        if !response.status().is_success() {
            return Err(fail(format!(
                "the gateway answered {} for the receipt",
                response.status()
            )));
        }
        response
            .json()
            .await
            .map_err(|e| fail(format!("the receipt does not parse: {e}")))
    }
}

fn urlencode(id: &str) -> String {
    id.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn backoff(attempt: u32, retry_after: Option<Duration>) -> Duration {
    retry_after
        .unwrap_or_else(|| Duration::from_secs(1) * 2u32.saturating_pow(attempt - 1))
        .min(Duration::from_secs(60))
}

#[async_trait]
impl LlmClient for AciClient {
    async fn create_message(&self, req: &MessageRequest<'_>) -> Result<LlmResponse> {
        let mut verified = self.gateway.verified().await?;
        let mut body = build_request(req, "max_tokens");
        // The gateway refuses (503 upstream_verification_failed) rather than forward to an
        // upstream it could not verify.
        let mut provider = json!({ "aci_verified": true });
        if self.gateway.policy.as_ref().is_ok_and(|p| p.require_zdr) {
            provider["zdr"] = true.into();
        }
        body["provider"] = provider;
        // The exact bytes sent, which the receipt must name.
        let sent = serde_json::to_vec(&body)?;
        let url = format!("{}/chat/completions", self.base_url);

        let mut attempt = 0;
        let mut reverified = false;
        let (headers, received) = loop {
            attempt += 1;
            let response = match self.post(&url, &sent).send().await {
                Ok(response) => response,
                // The gateway presented a key its attestation does not name: verify again once
                // (a rotated key comes with a new report), never send unpinned.
                Err(e) if tls::is_pin_mismatch(&e) => {
                    self.gateway.mark_stale();
                    if reverified {
                        return Err(AttestationError::new(
                            "channel",
                            "the gateway's TLS key is not the one its attestation names",
                        )
                        .into());
                    }
                    reverified = true;
                    verified = self.gateway.verified().await?;
                    attempt -= 1;
                    continue;
                }
                Err(e) if attempt < MAX_ATTEMPTS && (e.is_timeout() || e.is_connect()) => {
                    tokio::time::sleep(backoff(attempt, None)).await;
                    continue;
                }
                Err(e) => {
                    return Err(anyhow!(e).context("sending the request to the attested gateway"))
                }
            };
            let status = response.status();
            let headers = response.headers().clone();
            if headers
                .get("x-aci-keyset-digest")
                .and_then(|d| d.to_str().ok())
                .is_some_and(|d| d != verified.keyset_digest)
            {
                self.gateway.mark_stale();
            }
            let retry_after = headers
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok())
                .map(Duration::from_secs);
            let bytes = response
                .bytes()
                .await
                .context("reading the gateway's response")?;
            if status.is_success() {
                break (headers, bytes.to_vec());
            }
            // An error from the attested gateway, over the pinned channel.
            let error = ApiError::from_body(status.as_u16(), &String::from_utf8_lossy(&bytes));
            let retryable = status.as_u16() == 429
                || (status.is_server_error()
                    && error.code.as_deref() != Some("upstream_verification_failed"));
            if !retryable || attempt >= MAX_ATTEMPTS {
                return Err(anyhow::Error::new(error));
            }
            tokio::time::sleep(backoff(attempt, retry_after)).await;
        };

        // §9.3: the receipt for exactly these bytes, under the verified keyset (verifying the
        // gateway's new keyset first if the response named one).
        let receipt_id = headers
            .get("x-receipt-id")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
            .ok_or_else(|| {
                AttestationError::new("receipt", "the response carries no X-Receipt-Id")
            })?;
        let document = self.fetch_receipt(&receipt_id).await?;
        let facts = match receipt::check(&document, &verified, &sent, &received) {
            Err(e) if e.message.contains("another keyset") => {
                self.gateway.mark_stale();
                let renewed = self.gateway.verified().await?;
                receipt::check(&document, &renewed, &sent, &received)?
            }
            other => other?,
        };
        tracing::debug!(receipt = %facts.receipt_id, session = %facts.session_id, "attested response verified");
        parse_response(&String::from_utf8_lossy(&received))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_gateway_without_a_policy_refuses_before_sending() {
        let client = AciClient::new("https://llm.example.com/v1".into(), Some("k".into())).unwrap();
        let req = MessageRequest {
            model: "m",
            max_tokens: 10,
            reasoning_effort: None,
            system: "",
            tools: &[],
            messages: &[],
        };
        let err = client.create_message(&req).await.unwrap_err();
        assert_eq!(crate::llm::failure_code(&err), Some("attestation_failed"));
        assert!(
            err.to_string()
                .contains("no attestation policy for llm.example.com"),
            "{err}"
        );
    }

    #[test]
    fn model_entries_on_one_gateway_share_its_verification() {
        let a = AciClient::new("https://inference.phala.com/v1".into(), None).unwrap();
        let b = AciClient::new("https://inference.phala.com/v1/".into(), Some("k".into())).unwrap();
        assert!(Arc::ptr_eq(&a.gateway, &b.gateway));
        let c = AciClient::new("https://tee.redpill.ai/v1".into(), None).unwrap();
        assert!(!Arc::ptr_eq(&a.gateway, &c.gateway));
        assert_eq!(urlencode("rcpt/1 x"), "rcpt%2F1%20x");
    }

    mod local_gateway {
        use super::*;
        use axum::extract::{Path, State};
        use axum::http::{HeaderMap, StatusCode};
        use axum::response::IntoResponse;
        use ed25519_dalek::{Signer, SigningKey};
        use std::sync::OnceLock;

        /// What the gateway is told to do, and what it saw.
        #[derive(Default)]
        struct Gw {
            requests: Mutex<Vec<Vec<u8>>>,
            /// Answer this status and body instead of a completion.
            refuse: Mutex<Option<(u16, &'static str)>>,
            /// Sign a receipt whose response hash is wrong.
            lie_in_receipt: AtomicBool,
            received: Mutex<Option<Vec<u8>>>,
        }

        const RESPONSE: &str = r#"{"id":"chatcmpl-1","choices":[{"message":{"content":"hello there"},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":2}}"#;
        const DIGEST: &str =
            "sha256:5555555555555555555555555555555555555555555555555555555555555555";

        fn receipt_key() -> SigningKey {
            SigningKey::from_bytes(&[7; 32])
        }

        /// The test CA (trusted by the clients from now on) and a leaf for `localhost`.
        fn certs() -> &'static (
            rustls::pki_types::CertificateDer<'static>,
            rustls::pki_types::PrivateKeyDer<'static>,
            String,
        ) {
            static CERTS: OnceLock<(
                rustls::pki_types::CertificateDer<'static>,
                rustls::pki_types::PrivateKeyDer<'static>,
                String,
            )> = OnceLock::new();
            CERTS.get_or_init(|| {
                let ca_key = rcgen::KeyPair::generate().unwrap();
                let mut ca = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
                ca.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
                let ca = ca.self_signed(&ca_key).unwrap();
                let key = rcgen::KeyPair::generate().unwrap();
                let mut leaf =
                    rcgen::CertificateParams::new(vec!["localhost".to_string()]).unwrap();
                leaf.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
                let leaf = leaf.signed_by(&key, &ca, &ca_key).unwrap();
                *crate::aci::tls::tests::TEST_ROOT.lock().unwrap() = Some(ca.der().clone());
                let spki = crate::aci::tls::leaf_spki_sha256(leaf.der()).unwrap();
                (
                    leaf.der().clone(),
                    rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into()),
                    spki,
                )
            })
        }

        async fn completions(
            State(gw): State<Arc<Gw>>,
            body: axum::body::Bytes,
        ) -> axum::response::Response {
            gw.requests.lock().unwrap().push(body.to_vec());
            if let Some((status, body)) = *gw.refuse.lock().unwrap() {
                return (
                    StatusCode::from_u16(status).unwrap(),
                    [("content-type", "application/json")],
                    body,
                )
                    .into_response();
            }
            *gw.received.lock().unwrap() = Some(body.to_vec());
            let mut headers = HeaderMap::new();
            headers.insert("x-receipt-id", "rcpt-1".parse().unwrap());
            headers.insert("x-aci-keyset-digest", DIGEST.parse().unwrap());
            (StatusCode::OK, headers, RESPONSE).into_response()
        }

        async fn receipt(
            State(gw): State<Arc<Gw>>,
            Path(id): Path<String>,
            headers: HeaderMap,
        ) -> axum::response::Response {
            assert_eq!(id, "rcpt-1");
            assert_eq!(
                headers.get("authorization").unwrap(),
                "Bearer rp-key",
                "receipts are fetched with the key"
            );
            let sent = gw.received.lock().unwrap().clone().unwrap();
            let returned = if gw.lie_in_receipt.load(Ordering::SeqCst) {
                b"{}".as_slice()
            } else {
                RESPONSE.as_bytes()
            };
            let h = |b: &[u8]| aci_protocol::digest::sha256_hex(b);
            let mut doc = json!({
                "api_version": "aci/1", "receipt_id": "rcpt-1", "chat_id": "chatcmpl-1", "model": "m",
                "workload_keyset_digest": DIGEST, "endpoint": "/v1/chat/completions", "method": "POST",
                "served_at": 1_800_000_000u64, "key_id": "receipt-1",
                "event_log": [
                    { "type": "request.received", "body_hash": h(&sent) },
                    { "type": "request.forwarded", "body_hash": h(b"forwarded") },
                    { "type": "upstream.verified", "result": "verified", "required": true, "model_id": "m", "session_id": "ab".repeat(32) },
                    { "type": "response.returned", "body_hash": h(returned) },
                ],
            });
            let input = aci_protocol::receipt::receipt_signing_input(&doc).unwrap();
            doc["signature"] = hex::encode(receipt_key().sign(&input).to_bytes()).into();
            axum::Json(doc).into_response()
        }

        /// A local HTTPS gateway; its base URL.
        async fn serve(gw: Arc<Gw>) -> String {
            let (cert, key, _) = certs();
            let config = rustls::ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.clone()], key.clone_key())
            .unwrap();
            let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
            let app = axum::Router::new()
                .route("/v1/chat/completions", axum::routing::post(completions))
                .route("/v1/aci/receipts/{id}", axum::routing::get(receipt))
                .with_state(gw);
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            tokio::spawn(async move {
                loop {
                    let Ok((tcp, _)) = listener.accept().await else {
                        return;
                    };
                    let (acceptor, app) = (acceptor.clone(), app.clone());
                    tokio::spawn(async move {
                        let Ok(tls) = acceptor.accept(tcp).await else {
                            return;
                        };
                        let service = hyper_util::service::TowerToHyperService::new(app);
                        let _ = hyper_util::server::conn::auto::Builder::new(
                            hyper_util::rt::TokioExecutor::new(),
                        )
                        .serve_connection(hyper_util::rt::TokioIo::new(tls), service)
                        .await;
                    });
                }
            });
            format!("https://localhost:{port}/v1")
        }

        fn verified(base: &str, spki: &str) -> Verified {
            let host = "localhost".to_string();
            Verified {
                origin: reqwest::Url::parse(base)
                    .unwrap()
                    .origin()
                    .ascii_serialization(),
                host,
                keyset_digest: DIGEST.into(),
                keyset: aci_protocol::types::WorkloadKeyset {
                    subject: None,
                    not_after: u64::MAX,
                    receipt_signing_keys: vec![aci_protocol::types::KeyedPublicKey {
                        key_id: "receipt-1".into(),
                        algo: "ed25519".into(),
                        public_key_hex: hex::encode(receipt_key().verifying_key().as_bytes()),
                    }],
                    e2ee_public_keys: vec![],
                    tls_public_keys: vec![],
                },
                tls_pins: vec![spki.to_string()],
                compose_hash: String::new(),
                app_id: String::new(),
                tcb_status: "UpToDate".into(),
                expires_at: u64::MAX,
                checked_at: 0,
                source: String::new(),
            }
        }

        async fn setup() -> (Arc<Gw>, AciClient, String) {
            let spki = certs().2.clone();
            let gw = Arc::new(Gw::default());
            let base = serve(gw.clone()).await;
            let client = AciClient::new(base.clone(), Some("rp-key".into())).unwrap();
            client.gateway.install(verified(&base, &spki)).await;
            (gw, client, base)
        }

        fn request() -> (Vec<Value>, &'static str) {
            (vec![json!({ "role": "user", "content": "hi" })], "m")
        }

        #[tokio::test]
        async fn a_verified_exchange_returns_the_reply_and_its_receipt_matches_the_bytes() {
            let (gw, client, _) = setup().await;
            let (messages, model) = request();
            let req = MessageRequest {
                model,
                max_tokens: 10,
                reasoning_effort: None,
                system: "",
                tools: &[],
                messages: &messages,
            };
            let resp = client.create_message(&req).await.unwrap();
            assert_eq!(resp.content[0]["text"], "hello there");
            let sent: Value = serde_json::from_slice(&gw.requests.lock().unwrap()[0]).unwrap();
            assert_eq!(
                sent["provider"],
                json!({ "aci_verified": true }),
                "the gateway must refuse unverified upstreams"
            );
            assert_eq!(sent["model"], "m");
        }

        #[tokio::test]
        async fn a_receipt_for_other_bytes_fails_the_call() {
            let (gw, client, _) = setup().await;
            gw.lie_in_receipt.store(true, Ordering::SeqCst);
            let (messages, model) = request();
            let req = MessageRequest {
                model,
                max_tokens: 10,
                reasoning_effort: None,
                system: "",
                tools: &[],
                messages: &messages,
            };
            let err = client.create_message(&req).await.unwrap_err();
            assert_eq!(crate::llm::failure_code(&err), Some("attestation_failed"));
            assert!(
                err.to_string().contains("not the response cedar received"),
                "{err}"
            );
        }

        #[tokio::test]
        async fn a_server_key_the_attestation_does_not_name_gets_nothing() {
            let (gw, client, base) = setup().await;
            client
                .gateway
                .install(verified(&base, &"00".repeat(32)))
                .await;
            let (messages, model) = request();
            let req = MessageRequest {
                model,
                max_tokens: 10,
                reasoning_effort: None,
                system: "",
                tools: &[],
                messages: &messages,
            };
            let err = client.create_message(&req).await.unwrap_err();
            assert_eq!(crate::llm::failure_code(&err), Some("attestation_failed"));
            assert!(
                gw.requests.lock().unwrap().is_empty(),
                "the TLS handshake failed before a request was written"
            );
            // Re-verifying found no policy for localhost, so the host is unpinned and stays refused.
            assert!(client.gateway.pins.pinned("localhost").is_empty());
        }

        #[tokio::test]
        async fn out_of_credit_from_the_gateway_is_out_of_credit() {
            let (gw, client, _) = setup().await;
            *gw.refuse.lock().unwrap() = Some((
                402,
                r#"{"error":{"message":"Insufficient balance","type":"insufficient_quota","code":null}}"#,
            ));
            let (messages, model) = request();
            let req = MessageRequest {
                model,
                max_tokens: 10,
                reasoning_effort: None,
                system: "",
                tools: &[],
                messages: &messages,
            };
            let err = client.create_message(&req).await.unwrap_err();
            assert_eq!(crate::llm::failure_code(&err), Some("out_of_credit"));
            assert_eq!(gw.requests.lock().unwrap().len(), 1, "not retried");
        }
    }

    /// The live gateway, end to end: verify, then (with a RedPill key) one chat request and its
    /// receipt. `CEDAR_LIVE_ACI=1` runs it; `REDPILL_API_KEY` adds the request.
    #[tokio::test]
    async fn live_redpill_gateway() {
        if std::env::var("CEDAR_LIVE_ACI").is_err() {
            return;
        }
        let key = std::env::var("REDPILL_API_KEY").ok();
        let client = AciClient::new("https://api.redpill.ai/v1".into(), key.clone()).unwrap();
        let v = client.verification().await.unwrap();
        println!("verified: {}", serde_json::to_string_pretty(&*v).unwrap());
        assert_eq!(
            client.gateway.pins.observed("api.redpill.ai").as_deref(),
            v.tls_pins.first().map(String::as_str)
        );
        let Some(_) = key else { return };
        let messages = [json!({ "role": "user", "content": "Say hello in three words." })];
        let model = std::env::var("REDPILL_MODEL").unwrap_or_else(|_| "z-ai/glm-5.3".into());
        let req = MessageRequest {
            model: &model,
            max_tokens: 50,
            reasoning_effort: None,
            system: "",
            tools: &[],
            messages: &messages,
        };
        let resp = client.create_message(&req).await.unwrap();
        println!("reply: {:?}", resp.content);
    }
}
