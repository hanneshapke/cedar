//! What cedar accepts from an ACI gateway: reviewed values shipped in this repository
//! (`attestation/aci.json`), never taken from cedar-plg or the gateway itself.
//!
//! A gateway release changes its measured compose hash; the gateway announces Stable releases
//! three days ahead with their measurements. A release of cedar that does not list the new hash
//! refuses the new gateway (fail closed) until it is updated. `CEDAR_ACI_POLICY_FILE` points
//! cedar at another policy file, for a reviewer testing a release before it ships; runs then
//! say so in the logs.

use serde::Deserialize;
use std::sync::OnceLock;

use super::AttestationError;

/// The policy this release of cedar ships.
const BUILTIN: &str = include_str!("../../attestation/aci.json");

/// Environment variable naming a policy file to use instead of the built-in one.
pub const POLICY_FILE_ENV: &str = "CEDAR_ACI_POLICY_FILE";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub version: u32,
    pub services: Vec<ServicePolicy>,
}

/// One gateway deployment, reachable under one or more hostnames.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ServicePolicy {
    pub name: String,
    /// Hostnames the deployment serves; a model's base URL must use one of them.
    pub hosts: Vec<String>,
    /// Where the values below come from, for a reviewer: the release, its source, and how the
    /// values were checked.
    #[serde(default)]
    pub provenance: serde_json::Value,
    /// `sha256(app_compose)` of the accepted gateway releases, lowercase hex.
    pub accepted_compose_hashes: Vec<String>,
    /// The dstack app ids (20 bytes, lowercase hex) the deployment runs under.
    pub accepted_app_ids: Vec<String>,
    /// dstack KMS root public keys (compressed secp256k1, lowercase hex) the receipt key's
    /// custody chain may lead to.
    pub accepted_kms_roots: Vec<String>,
    /// Intel TCB statuses accepted for the gateway's platform, e.g. `UpToDate`.
    pub accepted_tcb_statuses: Vec<String>,
    /// The longest a keyset may claim to stay valid, from now. A report claiming more is
    /// refused (spec §3.1).
    pub max_keyset_lifetime_secs: u64,
    /// Ask the gateway to route only to providers that keep no prompts (`provider.zdr`).
    #[serde(default)]
    pub require_zdr: bool,
    /// Where Intel's TDX collateral is fetched from; Intel's own service by default.
    #[serde(default = "default_pcs_url")]
    pub pcs_url: String,
}

fn default_pcs_url() -> String {
    dcap_qvl::collateral::INTEL_PCS_URL.to_string()
}

impl Policy {
    pub fn parse(text: &str) -> Result<Self, String> {
        let policy: Policy =
            serde_json::from_str(text).map_err(|e| format!("invalid ACI policy: {e}"))?;
        if policy.version != 1 {
            return Err(format!("unsupported ACI policy version {}", policy.version));
        }
        for service in &policy.services {
            service.check()?;
        }
        Ok(policy)
    }

    /// The service a hostname belongs to.
    pub fn for_host(&self, host: &str) -> Option<&ServicePolicy> {
        let host = host.trim().trim_end_matches('.');
        self.services
            .iter()
            .find(|s| s.hosts.iter().any(|h| h.eq_ignore_ascii_case(host)))
    }
}

impl ServicePolicy {
    fn check(&self) -> Result<(), String> {
        let hex_of = |values: &[String], bytes: usize, what: &str| -> Result<(), String> {
            if values.is_empty() {
                return Err(format!("{}: no {what}", self.name));
            }
            for v in values {
                let ok = v.len() == bytes * 2
                    && v.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
                if !ok {
                    return Err(format!(
                        "{}: {what} {v:?} is not {bytes} bytes of lowercase hex",
                        self.name
                    ));
                }
            }
            Ok(())
        };
        if self.hosts.is_empty() {
            return Err(format!("{}: no hosts", self.name));
        }
        hex_of(&self.accepted_compose_hashes, 32, "accepted compose hash")?;
        hex_of(&self.accepted_app_ids, 20, "accepted app id")?;
        hex_of(&self.accepted_kms_roots, 33, "accepted KMS root")?;
        if self.accepted_tcb_statuses.is_empty() {
            return Err(format!("{}: no accepted TCB status", self.name));
        }
        if self.max_keyset_lifetime_secs == 0 {
            return Err(format!(
                "{}: max_keyset_lifetime_secs must be above 0",
                self.name
            ));
        }
        Ok(())
    }
}

/// The policy in force: the file `CEDAR_ACI_POLICY_FILE` names, else the built-in one. Read
/// once per process. A file that can't be read or parsed is an error for every attested call,
/// never a silent fallback to the built-in policy.
pub fn current() -> Result<&'static Policy, AttestationError> {
    static POLICY: OnceLock<Result<Policy, String>> = OnceLock::new();
    POLICY
        .get_or_init(|| {
            match std::env::var(POLICY_FILE_ENV)
                .ok()
                .filter(|p| !p.trim().is_empty())
            {
                Some(path) => {
                    tracing::warn!(
                        path,
                        "using a custom ACI attestation policy ({POLICY_FILE_ENV})"
                    );
                    std::fs::read_to_string(path.trim())
                        .map_err(|e| format!("reading {path}: {e}"))
                        .and_then(|text| Policy::parse(&text))
                }
                None => Policy::parse(BUILTIN),
            }
        })
        .as_ref()
        .map_err(|e| AttestationError::new("policy", e.clone()))
}

/// The policy for the host of `base_url`, or why there is none.
pub fn for_base_url(base_url: &str) -> Result<ServicePolicy, AttestationError> {
    let url = reqwest::Url::parse(base_url).map_err(|e| {
        AttestationError::new("policy", format!("invalid base URL {base_url:?}: {e}"))
    })?;
    if url.scheme() != "https" {
        return Err(AttestationError::new(
            "policy",
            "an attested gateway is only reached over https",
        ));
    }
    let host = url.host_str().ok_or_else(|| {
        AttestationError::new("policy", format!("base URL {base_url:?} has no host"))
    })?;
    current()?.for_host(host).cloned().ok_or_else(|| {
        AttestationError::new(
            "policy",
            format!("this release of cedar has no attestation policy for {host}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_policy_parses_and_covers_the_redpill_hosts() {
        let policy = Policy::parse(BUILTIN).unwrap();
        for host in [
            "api.redpill.ai",
            "tee.redpill.ai",
            "inference.phala.com",
            "API.RedPill.AI.",
        ] {
            assert!(policy.for_host(host).is_some(), "{host}");
        }
        assert!(policy.for_host("api.openai.com").is_none());
    }

    #[test]
    fn malformed_values_are_refused() {
        let mut policy: serde_json::Value = serde_json::from_str(BUILTIN).unwrap();
        policy["services"][0]["accepted_compose_hashes"] = serde_json::json!(["E9D8"]);
        assert!(Policy::parse(&policy.to_string())
            .unwrap_err()
            .contains("compose hash"));
        let mut policy: serde_json::Value = serde_json::from_str(BUILTIN).unwrap();
        policy["services"][0]["accepted_kms_roots"] = serde_json::json!([]);
        assert!(Policy::parse(&policy.to_string())
            .unwrap_err()
            .contains("KMS root"));
        let mut policy: serde_json::Value = serde_json::from_str(BUILTIN).unwrap();
        policy["services"][0]["surprise"] = serde_json::json!(1);
        assert!(Policy::parse(&policy.to_string()).is_err());
    }

    #[test]
    fn only_https_bases_with_a_policy_are_accepted() {
        assert!(for_base_url("https://api.redpill.ai/v1").is_ok());
        assert_eq!(
            for_base_url("http://api.redpill.ai/v1").unwrap_err().step,
            "policy"
        );
        assert!(for_base_url("https://example.com/v1")
            .unwrap_err()
            .message
            .contains("no attestation policy"));
    }
}
