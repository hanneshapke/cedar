//! TLS for the connections cedar and cedar-chat open themselves (model providers, search and
//! tool APIs, push services, webhooks): the key exchange is X25519MLKEM768 wherever the other
//! side offers it, so what is recorded off the wire today can't be opened by a quantum computer
//! later. Servers that don't know it yet get X25519 as before.
//!
//! Neither server ends TLS for its own clients (they listen on plain HTTP behind Tailscale or a
//! reverse proxy), so that side is the proxy's to set up; see docs/credentials.md.
//!
//! rustls takes its algorithms from a process-wide provider. [`install`] makes that AWS-LC's,
//! with the hybrid group first. reqwest, lettre and the WebSocket client all pick it up. Without
//! it they use what they were built with, which has no post-quantum group.

use std::sync::OnceLock;

/// Make AWS-LC the process's TLS provider, once. Call it before the first connection: first
/// thing in `main`, and wherever a library entry point may run without one (tests).
pub fn install() {
    static DONE: OnceLock<()> = OnceLock::new();
    DONE.get_or_init(|| {
        // An `Err` means another provider was installed first, which then stays.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    });
}

/// The key exchange this process offers first, by its IANA name (`X25519MLKEM768`).
pub fn preferred_key_exchange() -> Option<String> {
    let provider = rustls::crypto::CryptoProvider::get_default()?;
    provider.kx_groups.first().map(|group| format!("{:?}", group.name()))
}

/// Whether the connections this process opens offer a post-quantum key exchange first.
pub fn post_quantum() -> bool {
    preferred_key_exchange().is_some_and(|name| name.contains("MLKEM"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hybrid_group_is_offered_first() {
        install();
        install();
        assert_eq!(preferred_key_exchange().as_deref(), Some("X25519MLKEM768"));
        assert!(post_quantum());
    }
}
