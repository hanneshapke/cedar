//! Verified private inference over the Attested Confidential Inference protocol (ACI, `aci/1`).
//!
//! The RedPill / Phala private AI gateway (`api.redpill.ai`, `tee.redpill.ai`,
//! `inference.phala.com`) runs inside an Intel TDX enclave and proves it: a fresh attestation
//! report binds the gateway's keys (TLS, receipt signing) to a hardware quote over cedar's own
//! nonce. A model entry registered with `"attestation": "aci"` gets an [`AciClient`] instead of
//! the plain chat-completions client. Before it sends a prompt it:
//!
//! 1. fetches `GET /v1/aci/attestation?nonce=<fresh>` and verifies it ([`verify`]): the TDX quote
//!    to Intel's root, the keyset digest and nonce binding, the keyset's expiry, the event log
//!    replayed to the quote's RTMR3, the measured compose hash and app id against the policy
//!    this repository ships ([`policy`]), the dstack KMS custody chain behind the receipt key,
//!    and the TLS key the report names for the host;
//! 2. sends the request only over TLS pinned to that key ([`tls`]), with
//!    `"provider": {"aci_verified": true}` so the gateway refuses any upstream it could not
//!    verify;
//! 3. checks the signed receipt for the exchange ([`receipt`]): signed by the attested receipt
//!    key, over the exact request and response bytes, citing a verified upstream session.
//!
//! Any failure is an [`AttestationError`]: the run fails with `error_code: "attestation_failed"`
//! and, before step 2, nothing was sent. Nothing falls back to an unverified connection.
//!
//! What this proves, and what it does not, is the gateway's trust boundary: the gateway sees the
//! prompt in plaintext inside its enclave; the upstream that serves the model is verified by the
//! gateway, with evidence that varies by provider (the receipt names the session).

pub mod client;
pub mod policy;
pub mod receipt;
pub mod tls;
pub mod verify;

pub use client::AciClient;

/// `ModelEntry::attestation` for models served through an ACI gateway.
pub const ATTESTATION_ACI: &str = "aci";

/// Why an attested model call was refused. It travels inside `anyhow::Error`;
/// `llm::failure_code` maps it to `attestation_failed`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("verified private inference: {step}: {message}")]
pub struct AttestationError {
    /// The check that failed: `policy`, `report`, `quote`, `binding`, `expiry`, `measurement`,
    /// `custody`, `channel` or `receipt`.
    pub step: &'static str,
    pub message: String,
}

impl AttestationError {
    pub fn new(step: &'static str, message: impl Into<String>) -> Self {
        Self {
            step,
            message: message.into(),
        }
    }
}
