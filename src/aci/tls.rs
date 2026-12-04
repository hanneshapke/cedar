//! TLS for an attested gateway: the connection is accepted only when the server's leaf key is
//! one the verified attestation report names for that host (spec §1.1, SPKI pinning).
//!
//! Two clients share one [`Pins`] table:
//!
//! - the **report client** fetches attestation reports. A report authenticates itself through
//!   its quote, so this client does not need a pin; it records the leaf key each handshake
//!   presented, for the record.
//! - the **pinned client** carries prompts and receipts. A handshake to a host without pins, or
//!   presenting any other key, fails before a byte of the request is written.
//!
//! Both also validate the certificate chain to the WebPKI roots compiled into cedar, as a
//! second, independent check.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    CertificateError, DigitallySignedStruct, Error as RustlsError, OtherError, SignatureScheme,
};
use sha2::{Digest, Sha256};

/// Per-host pins (SPKI SHA-256, lowercase hex) and the last key each host presented.
#[derive(Debug, Default)]
pub struct Pins {
    pins: Mutex<HashMap<String, Vec<String>>>,
    observed: Mutex<HashMap<String, String>>,
}

impl Pins {
    /// Enforce `spkis` on every later handshake of the pinned client to `host`.
    pub fn pin(&self, host: &str, spkis: &[String]) {
        let mut spkis: Vec<String> = spkis.iter().map(|s| s.to_ascii_lowercase()).collect();
        spkis.sort();
        spkis.dedup();
        self.pins
            .lock()
            .unwrap()
            .insert(host.to_ascii_lowercase(), spkis);
    }

    /// Drop the pins of `host`: the pinned client then refuses it until it is pinned again.
    pub fn unpin(&self, host: &str) {
        self.pins.lock().unwrap().remove(&host.to_ascii_lowercase());
    }

    pub fn pinned(&self, host: &str) -> Vec<String> {
        self.pins
            .lock()
            .unwrap()
            .get(&host.to_ascii_lowercase())
            .cloned()
            .unwrap_or_default()
    }

    /// The leaf key `host` presented on its latest handshake with either client.
    pub fn observed(&self, host: &str) -> Option<String> {
        self.observed
            .lock()
            .unwrap()
            .get(&host.to_ascii_lowercase())
            .cloned()
    }

    fn check(&self, host: &str, spki: &str, enforce: bool) -> Result<(), RustlsError> {
        if enforce {
            let pins = self.pins.lock().unwrap();
            let accepted = pins.get(host).is_some_and(|p| p.iter().any(|k| k == spki));
            if !accepted {
                return Err(RustlsError::InvalidCertificate(CertificateError::Other(
                    OtherError(Arc::new(PinMismatch)),
                )));
            }
        }
        self.observed
            .lock()
            .unwrap()
            .insert(host.to_string(), spki.to_string());
        Ok(())
    }
}

/// The server's TLS key is not one the verified attestation names for the host.
#[derive(Debug)]
pub struct PinMismatch;

impl std::fmt::Display for PinMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the server's TLS key is not the one its attestation names")
    }
}

impl std::error::Error for PinMismatch {}

/// Whether `error` failed because a handshake presented an unpinned key.
pub fn is_pin_mismatch(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut next = Some(error);
    while let Some(e) = next {
        if let Some(RustlsError::InvalidCertificate(CertificateError::Other(OtherError(inner)))) =
            e.downcast_ref::<RustlsError>()
        {
            if inner.is::<PinMismatch>() {
                return true;
            }
        }
        // The connector carries the rustls error inside io::Errors, which `source()` skips.
        next = match e.downcast_ref::<std::io::Error>() {
            Some(io) => io
                .get_ref()
                .map(|inner| inner as &(dyn std::error::Error + 'static)),
            None => e.source(),
        };
    }
    false
}

/// SHA-256 of the leaf certificate's SubjectPublicKeyInfo, lowercase hex: what the keyset's
/// `tls_public_keys[].spki_sha256` names.
pub fn leaf_spki_sha256(cert: &CertificateDer<'_>) -> Result<String, RustlsError> {
    let cert = webpki::EndEntityCert::try_from(cert)
        .map_err(|_| RustlsError::InvalidCertificate(CertificateError::BadEncoding))?;
    Ok(hex::encode(Sha256::digest(
        cert.subject_public_key_info().as_ref(),
    )))
}

struct PinningVerifier {
    webpki: Arc<dyn ServerCertVerifier>,
    pins: Arc<Pins>,
    enforce: bool,
}

impl std::fmt::Debug for PinningVerifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PinningVerifier")
            .field("enforce", &self.enforce)
            .finish()
    }
}

impl ServerCertVerifier for PinningVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, RustlsError> {
        let host = match server_name {
            ServerName::DnsName(name) => name.as_ref().to_ascii_lowercase(),
            other => {
                return Err(RustlsError::General(format!(
                    "an attested gateway is reached by name, not {other:?}"
                )))
            }
        };
        self.webpki.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        )?;
        self.pins
            .check(&host, &leaf_spki_sha256(end_entity)?, self.enforce)?;
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        self.webpki.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        self.webpki.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.webpki.supported_verify_schemes()
    }
}

fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn roots() -> Arc<rustls::RootCertStore> {
    #[allow(unused_mut)]
    let mut store = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    #[cfg(test)]
    if let Some(root) = tests::TEST_ROOT.lock().unwrap().clone() {
        store.add(root).expect("the test root parses");
    }
    Arc::new(store)
}

fn client(pins: Arc<Pins>, enforce: bool, timeout: Duration) -> anyhow::Result<reqwest::Client> {
    let provider = provider();
    let webpki =
        rustls::client::WebPkiServerVerifier::builder_with_provider(roots(), provider.clone())
            .build()?;
    let tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(PinningVerifier {
            webpki,
            pins,
            enforce,
        }))
        .with_no_client_auth();
    Ok(reqwest::Client::builder()
        .use_preconfigured_tls(tls)
        // A redirect would take the exchange to an address nothing attested (EHBP's lesson).
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(timeout)
        .build()?)
}

/// The client for attestation reports: records keys, enforces none.
pub fn report_client(pins: Arc<Pins>) -> anyhow::Result<reqwest::Client> {
    client(pins, false, Duration::from_secs(30))
}

/// The client for prompts and receipts: refuses any key that is not pinned for its host.
pub fn pinned_client(pins: Arc<Pins>, timeout: Duration) -> anyhow::Result<reqwest::Client> {
    client(pins, true, timeout)
}

/// A client for Intel's collateral service: ordinary WebPKI, no pins.
pub fn plain_client() -> anyhow::Result<reqwest::Client> {
    let tls = rustls::ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots())
        .with_no_client_auth();
    Ok(reqwest::Client::builder()
        .use_preconfigured_tls(tls)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build()?)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A root certificate the tests' local gateway is issued under, trusted by the clients
    /// built after it is set.
    pub(crate) static TEST_ROOT: Mutex<Option<CertificateDer<'static>>> = Mutex::new(None);

    #[test]
    fn pins_are_per_host_and_unpinned_hosts_are_refused_when_enforcing() {
        let pins = Pins::default();
        assert!(
            pins.check("a.example", "aa", true).is_err(),
            "no pin: refused"
        );
        assert!(
            pins.check("a.example", "aa", false).is_ok(),
            "the report client only records"
        );
        assert_eq!(pins.observed("A.example").as_deref(), Some("aa"));

        pins.pin("A.Example", &["BB".into(), "bb".into()]);
        assert_eq!(pins.pinned("a.example"), ["bb"]);
        assert!(pins.check("a.example", "bb", true).is_ok());
        let refused = pins.check("a.example", "cc", true).unwrap_err();
        assert!(is_pin_mismatch(&refused));
        assert!(
            pins.check("b.example", "bb", true).is_err(),
            "pins don't carry to other hosts"
        );

        pins.unpin("a.example");
        assert!(pins.check("a.example", "bb", true).is_err());
    }
}
