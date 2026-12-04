//! Verifying an ACI gateway's attestation report (spec §9.1) under cedar's policy.
//!
//! [`appraise`] is the whole decision and does no I/O: the report, the nonce cedar sent, Intel's
//! collateral for the quote, the policy and the time. [`fetch_and_verify`] fetches the report and
//! the collateral and calls it. Every check must pass; there is no "unknown is fine".

use std::time::{SystemTime, UNIX_EPOCH};

use aci_protocol::types::{AttestationReport, WorkloadKeyset};
use dcap_qvl::collateral::CollateralClient;
use dcap_qvl::configs::DefaultConfig;
use dcap_qvl::http::{HttpClient, HttpResponse};
use dcap_qvl::quote::{Quote, Report};
use dcap_qvl::QuoteCollateralV3;
use rand::RngCore;

use super::policy::ServicePolicy;
use super::AttestationError;

/// What a passing verification established, and what the client binds its traffic to.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Verified {
    /// `https://host`, the origin the report was fetched from and requests go to.
    pub origin: String,
    pub host: String,
    pub keyset_digest: String,
    #[serde(skip)]
    pub keyset: WorkloadKeyset,
    /// The TLS keys (SPKI SHA-256) the report names for `host`.
    pub tls_pins: Vec<String>,
    /// The measured `sha256(app_compose)`.
    pub compose_hash: String,
    pub app_id: String,
    /// Intel's verdict on the gateway platform's TCB, e.g. `UpToDate`.
    pub tcb_status: String,
    /// The keyset's `not_after` (Unix seconds): verify again by then.
    pub expires_at: u64,
    pub checked_at: u64,
    /// Source the report declares (`repo_url@repo_commit`); corroborated by the measured compose.
    pub source: String,
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// A fresh 32-byte nonce as 64 lowercase hex characters (spec §3.2).
pub fn fresh_nonce() -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

fn fail(step: &'static str, message: impl Into<String>) -> AttestationError {
    AttestationError::new(step, message)
}

fn report_data_slot(report: &Report) -> &[u8; 64] {
    match report {
        Report::SgxEnclave(r) => &r.report_data,
        Report::TD10(r) => &r.report_data,
        Report::TD15(r) => &r.base.report_data,
        Report::TD15Ex(r) => &r.base.base.report_data,
    }
}

fn rtmr3(report: &Report) -> Option<&[u8; 48]> {
    match report {
        Report::SgxEnclave(_) => None,
        Report::TD10(r) => Some(&r.rt_mr3),
        Report::TD15(r) => Some(&r.base.rt_mr3),
        Report::TD15Ex(r) => Some(&r.base.base.rt_mr3),
    }
}

/// The raw quote in a report's evidence.
pub fn quote_bytes(report: &AttestationReport) -> Result<Vec<u8>, AttestationError> {
    aci_verify::quote::quote_bytes(&report.attestation.evidence)
        .map_err(|e| fail("quote", e.to_string()))
}

/// Decide whether `report`, fetched from `origin` with `nonce`, is a gateway cedar may send
/// prompts to. `collateral` is Intel's collateral for the report's quote.
pub fn appraise(
    report: &AttestationReport,
    origin: &str,
    nonce: &str,
    collateral: &QuoteCollateralV3,
    policy: &ServicePolicy,
    now: u64,
) -> Result<Verified, AttestationError> {
    if report.api_version != "aci/1" {
        return Err(fail(
            "report",
            format!("unsupported ACI version {:?}", report.api_version),
        ));
    }
    let evidence = &report.attestation.evidence;

    // §9.1(1): the quote verifies to Intel's root, is a TDX quote, its TCB is acceptable, and
    // its report-data slot carries the report's report_data.
    if report.attestation.tee_type != "tdx" {
        return Err(fail(
            "quote",
            format!(
                "expected a TDX gateway, the report says {:?}",
                report.attestation.tee_type
            ),
        ));
    }
    let raw = quote_bytes(report)?;
    let quote =
        Quote::parse(&raw).map_err(|e| fail("quote", format!("the quote does not parse: {e}")))?;
    let verified_quote =
        dcap_qvl::verify::rustcrypto::verify(&raw, collateral, now).map_err(|e| {
            fail(
                "quote",
                format!("the TDX quote does not verify to Intel's root: {e:#}"),
            )
        })?;
    if verified_quote.report.is_sgx() {
        return Err(fail("quote", "the quote is an SGX quote, not TDX"));
    }
    if !policy
        .accepted_tcb_statuses
        .iter()
        .any(|s| s == &verified_quote.status)
    {
        return Err(fail(
            "quote",
            format!(
                "the gateway platform's TCB status is {}",
                verified_quote.status
            ),
        ));
    }
    let claimed_report_data = aci_verify::decode_hex_32(&report.attestation.report_data_hex)
        .map_err(|e| fail("binding", format!("report_data: {e}")))?;
    aci_verify::quote::quote_binds_report_data(
        evidence,
        report_data_slot(&quote.report),
        claimed_report_data,
    )
    .map_err(|e| fail("binding", e.to_string()))?;

    // §9.1(2–3): the keyset digest, the statement over cedar's nonce, and expiry.
    let validated = aci_verify::report::validate_aci_report_binding(report, Some(nonce), now, None)
        .map_err(|e| match e {
            aci_verify::report::AciReportValidationError::KeysetExpired => {
                fail("expiry", e.to_string())
            }
            other => fail("binding", other.to_string()),
        })?;
    let keyset = validated.keyset;
    if keyset.not_after.saturating_sub(now) > policy.max_keyset_lifetime_secs {
        return Err(fail(
            "expiry",
            format!(
                "the keyset claims to stay valid until {}, beyond what the policy allows",
                keyset.not_after
            ),
        ));
    }

    // §9.1(4): the event log replays to the quote's RTMR3, the measured compose and app id are
    // the policy's, and the report declares its source.
    let provenance = &report.attestation.source_provenance;
    let source = match (
        &provenance.repo_url,
        &provenance.repo_commit,
        &provenance.image_digest,
    ) {
        (Some(url), Some(commit), _) => format!("{url}@{commit}"),
        (_, _, Some(digest)) => digest.clone(),
        _ => {
            return Err(fail(
                "measurement",
                "the report declares no source provenance",
            ))
        }
    };
    let events =
        aci_verify::dstack::verify_dstack_event_log(evidence, rtmr3(&verified_quote.report))
            .map_err(|e| fail("measurement", e))?;
    let compose_hash = aci_verify::dstack::verify_dstack_compose_measurement(evidence, &events)
        .map_err(|e| fail("measurement", e))?;
    if !policy
        .accepted_compose_hashes
        .iter()
        .any(|h| h.eq_ignore_ascii_case(&compose_hash))
    {
        return Err(fail(
            "measurement",
            format!(
                "the gateway runs compose {compose_hash}, which this release of cedar does not list; \
                 a newer cedar may accept it"
            ),
        ));
    }
    let app_id = hex::encode(
        aci_verify::dstack::dstack_app_id(&events).map_err(|e| fail("measurement", e))?,
    );
    if !policy
        .accepted_app_ids
        .iter()
        .any(|a| a.eq_ignore_ascii_case(&app_id))
    {
        return Err(fail(
            "measurement",
            format!("the gateway runs as app {app_id}, which the policy does not list"),
        ));
    }

    // §9.1(5): the receipt key is held under the dstack KMS chain, from the measured app id to a
    // KMS root the policy accepts.
    let custody = aci_verify::dstack::verify_dstack_kms_receipt_custody(
        evidence,
        &keyset,
        &hex::decode(&app_id).unwrap_or_default(),
    )
    .map_err(|e| fail("custody", e.to_string()))?;
    if !policy
        .accepted_kms_roots
        .iter()
        .any(|r| r.eq_ignore_ascii_case(&custody.root_public_key))
    {
        return Err(fail(
            "custody",
            format!(
                "the receipt key leads to KMS root {}, which the policy does not list",
                custody.root_public_key
            ),
        ));
    }

    // §9.1(6): the TLS key the report names for this host, which the pinned client enforces.
    let tls_pins = aci_verify::channel::declared_tls_pins(&keyset, evidence, origin)
        .map_err(|e| fail("channel", e.to_string()))?;
    let host = reqwest::Url::parse(origin)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        .ok_or_else(|| fail("channel", format!("invalid origin {origin:?}")))?;

    Ok(Verified {
        origin: origin.to_string(),
        host,
        keyset_digest: validated.workload_keyset_digest,
        expires_at: keyset.not_after,
        keyset,
        tls_pins,
        compose_hash,
        app_id,
        tcb_status: verified_quote.status,
        checked_at: now,
        source,
    })
}

/// Intel's collateral service, over cedar's own TLS stack.
struct CollateralHttp(reqwest::Client);

impl HttpClient for CollateralHttp {
    async fn get(&self, url: &str) -> anyhow::Result<HttpResponse> {
        let response = self.0.get(url).send().await?;
        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .filter_map(|(k, v)| Some((k.as_str().to_string(), v.to_str().ok()?.to_string())))
            .collect();
        let body = response.bytes().await?.to_vec();
        Ok(HttpResponse {
            status,
            headers,
            body,
        })
    }
}

/// Intel's collateral for `raw_quote`, from the policy's collateral service.
pub async fn fetch_collateral(
    raw_quote: &[u8],
    pcs_url: &str,
) -> Result<QuoteCollateralV3, AttestationError> {
    let http = super::tls::plain_client().map_err(|e| fail("quote", e.to_string()))?;
    CollateralClient::<DefaultConfig, _>::new(CollateralHttp(http), pcs_url)
        .fetch(raw_quote)
        .await
        .map_err(|e| {
            fail(
                "quote",
                format!("could not fetch Intel's collateral from {pcs_url}: {e:#}"),
            )
        })
}

/// Fetch a fresh report from `origin` with the report client and verify it.
pub async fn fetch_and_verify(
    report_http: &reqwest::Client,
    origin: &str,
    policy: &ServicePolicy,
) -> Result<Verified, AttestationError> {
    let nonce = fresh_nonce();
    let url = format!(
        "{}/v1/aci/attestation?nonce={nonce}",
        origin.trim_end_matches('/')
    );
    let response = report_http.get(&url).send().await.map_err(|e| {
        fail(
            "report",
            format!("could not fetch the attestation report from {origin}: {e}"),
        )
    })?;
    if !response.status().is_success() {
        return Err(fail(
            "report",
            format!(
                "{origin} answered {} for its attestation report",
                response.status()
            ),
        ));
    }
    let report: AttestationReport = response.json().await.map_err(|e| {
        fail(
            "report",
            format!("the attestation report from {origin} does not parse: {e}"),
        )
    })?;
    let collateral = fetch_collateral(&quote_bytes(&report)?, &policy.pcs_url).await?;
    appraise(&report, origin, &nonce, &collateral, policy, now_secs())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A report fetched from `api.redpill.ai` with a known nonce, and Intel's collateral for its
    /// quote, fetched at `AT` (tests/fixtures/aci/README.md says how they were captured).
    pub(crate) struct Fixture {
        pub report: AttestationReport,
        pub nonce: String,
        pub collateral: QuoteCollateralV3,
        pub at: u64,
    }

    pub(crate) fn fixture() -> Fixture {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/aci");
        let read = |name: &str| std::fs::read_to_string(format!("{dir}/{name}")).unwrap();
        let meta: serde_json::Value = serde_json::from_str(&read("capture.json")).unwrap();
        Fixture {
            report: serde_json::from_str(&read("report.json")).unwrap(),
            nonce: meta["nonce"].as_str().unwrap().to_string(),
            collateral: serde_json::from_str(&read("collateral.json")).unwrap(),
            at: meta["captured_at"].as_u64().unwrap(),
        }
    }

    pub(crate) fn policy() -> ServicePolicy {
        super::super::policy::for_base_url("https://api.redpill.ai/v1").unwrap()
    }

    const ORIGIN: &str = "https://api.redpill.ai";

    /// Captures `tests/fixtures/aci` from the live gateway and prints what the policy needs.
    /// `CEDAR_CAPTURE_ACI=1` runs it.
    #[tokio::test]
    async fn capture_fixture() {
        if std::env::var("CEDAR_CAPTURE_ACI").is_err() {
            return;
        }
        let nonce = fresh_nonce();
        let http = super::super::tls::report_client(Default::default()).unwrap();
        let body = http
            .get(format!("{ORIGIN}/v1/aci/attestation?nonce={nonce}"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        let report: AttestationReport = serde_json::from_str(&body).unwrap();
        let collateral = fetch_collateral(
            &quote_bytes(&report).unwrap(),
            dcap_qvl::collateral::INTEL_PCS_URL,
        )
        .await
        .unwrap();
        let at = now_secs();
        let raw = quote_bytes(&report).unwrap();
        let q = dcap_qvl::verify::rustcrypto::verify(&raw, &collateral, at).unwrap();
        let ev = &report.attestation.evidence;
        let events = aci_verify::dstack::verify_dstack_event_log(ev, rtmr3(&q.report)).unwrap();
        let compose = aci_verify::dstack::verify_dstack_compose_measurement(ev, &events).unwrap();
        let app_id = aci_verify::dstack::dstack_app_id(&events).unwrap();
        let keyset: WorkloadKeyset =
            serde_json::from_value(report.attestation.workload_keyset.clone()).unwrap();
        let custody =
            aci_verify::dstack::verify_dstack_kms_receipt_custody(ev, &keyset, &app_id).unwrap();
        println!(
            "tcb {} advisories {:?}\ncompose {compose}\napp_id {}\nkms root {}",
            q.status,
            q.advisory_ids,
            hex::encode(&app_id),
            custody.root_public_key
        );
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/aci");
        std::fs::write(format!("{dir}/report.json"), body).unwrap();
        std::fs::write(
            format!("{dir}/collateral.json"),
            serde_json::to_string_pretty(&collateral).unwrap(),
        )
        .unwrap();
        let meta = serde_json::json!({ "origin": ORIGIN, "nonce": nonce, "captured_at": at });
        std::fs::write(
            format!("{dir}/capture.json"),
            serde_json::to_string_pretty(&meta).unwrap() + "\n",
        )
        .unwrap();
    }

    #[test]
    fn the_captured_gateway_report_verifies() {
        let f = fixture();
        let v = appraise(&f.report, ORIGIN, &f.nonce, &f.collateral, &policy(), f.at).unwrap();
        assert_eq!(v.host, "api.redpill.ai");
        assert_eq!(
            v.tls_pins,
            ["08ef73dce9d18eeec450dc0e5dabe1a3da2b1d8f06be83e9f8329574fe507e59"]
        );
        assert_eq!(
            v.compose_hash,
            "e9d893dc8e30a91fab7bda1563419301fe625b85309f34c1ee4363c100c99ace"
        );
        assert_eq!(v.app_id, "89c51ab856bee41efe78c40309a4deb277a02a0f");
        assert_eq!(v.keyset_digest, f.report.workload_keyset_digest);
        assert!(v.source.contains("private-ai-gateway"));
    }

    fn refused(
        f: &Fixture,
        report: &AttestationReport,
        nonce: &str,
        policy: &ServicePolicy,
        at: u64,
    ) -> AttestationError {
        appraise(report, ORIGIN, nonce, &f.collateral, policy, at).unwrap_err()
    }

    #[test]
    fn every_check_fails_closed() {
        let f = fixture();
        let p = policy();

        // Another nonce: a replayed report.
        assert_eq!(
            refused(&f, &f.report, &"ab".repeat(32), &p, f.at).step,
            "binding"
        );

        // A keyset edited after the quote was taken (an extra TLS key for an attacker).
        let mut tampered = f.report.clone();
        tampered.attestation.workload_keyset["tls_public_keys"][0]["spki_sha256"] =
            "00".repeat(32).into();
        assert_eq!(refused(&f, &tampered, &f.nonce, &p, f.at).step, "binding");

        // A quote with one byte changed.
        let mut tampered = f.report.clone();
        let mut quote =
            hex::decode(f.report.attestation.evidence["quote"].as_str().unwrap()).unwrap();
        quote[700] ^= 1;
        tampered.attestation.evidence["quote"] = hex::encode(quote).into();
        assert_eq!(refused(&f, &tampered, &f.nonce, &p, f.at).step, "quote");

        // After the keyset's expiry.
        let expired = refused(
            &f,
            &f.report,
            &f.nonce,
            &p,
            f.report.attestation.workload_keyset["not_after"]
                .as_u64()
                .unwrap(),
        );
        assert!(matches!(expired.step, "expiry" | "quote"), "{expired}");

        // A compose, app or KMS root the policy does not list.
        let mut other = p.clone();
        other.accepted_compose_hashes = vec!["11".repeat(32)];
        let err = refused(&f, &f.report, &f.nonce, &other, f.at);
        assert_eq!(err.step, "measurement");
        assert!(err.message.contains("does not list"), "{err}");
        let mut other = p.clone();
        other.accepted_app_ids = vec!["22".repeat(20)];
        assert_eq!(
            refused(&f, &f.report, &f.nonce, &other, f.at).step,
            "measurement"
        );
        let mut other = p.clone();
        other.accepted_kms_roots = vec![format!("02{}", "33".repeat(32))];
        assert_eq!(
            refused(&f, &f.report, &f.nonce, &other, f.at).step,
            "custody"
        );

        // An app_compose that is not what was measured.
        let mut tampered = f.report.clone();
        tampered.attestation.evidence["app_compose"] = "{}".into();
        assert_eq!(
            refused(&f, &tampered, &f.nonce, &p, f.at).step,
            "measurement"
        );

        // A TCB status the policy does not accept, and a keyset lifetime beyond the policy's.
        let mut other = p.clone();
        other.accepted_tcb_statuses = vec!["NeverSeen".into()];
        assert_eq!(refused(&f, &f.report, &f.nonce, &other, f.at).step, "quote");
        let mut other = p.clone();
        other.max_keyset_lifetime_secs = 60;
        assert_eq!(
            refused(&f, &f.report, &f.nonce, &other, f.at).step,
            "expiry"
        );

        // The report's own TLS binding names another host.
        assert_eq!(
            appraise(
                &f.report,
                "https://tee.redpill.ai",
                &f.nonce,
                &f.collateral,
                &p,
                f.at
            )
            .unwrap_err()
            .step,
            "channel"
        );
    }
}
