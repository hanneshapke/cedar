//! The sealing scheme against another implementation: a message Go's standard library sealed
//! (HPKE with X-Wing) has to open here, which checks the X-Wing combiner and HPKE's key schedule,
//! neither of which AWS-LC does for us.

use cedar_vault::pq::{SealKeyPair, Sealed, SEAL_ENC_LEN};

#[test]
fn a_message_sealed_by_gos_hpke_opens() {
    let kat: serde_json::Value = serde_json::from_str(include_str!("data/hpke_xwing_go.json")).unwrap();
    let field = |name: &str| kat[name].as_str().unwrap();
    let keys = SealKeyPair::from_private(&hex::decode(field("private")).unwrap(), &hex::decode(field("public")).unwrap()).unwrap();
    let message = hex::decode(field("message")).unwrap();
    let sealed = Sealed { enc: message[..SEAL_ENC_LEN].to_vec(), ciphertext: message[SEAL_ENC_LEN..].to_vec() };
    let plain = keys.open(field("info").as_bytes(), field("aad").as_bytes(), &sealed).unwrap();
    assert_eq!(plain.as_slice(), field("plaintext").as_bytes());
}

/// What each client seals opens here: the chat page in a browser (chat/static/seal.js: WebCrypto's
/// ML-KEM-768 and X25519, its own SHA3-256 and HPKE key schedule), the Android app (Conscrypt) and
/// the iOS app (CryptoKit). All are sealed to the key of the Go file.
#[test]
fn what_the_clients_seal_opens() {
    let keys: serde_json::Value = serde_json::from_str(include_str!("data/hpke_xwing_go.json")).unwrap();
    let key = |name: &str| hex::decode(keys[name].as_str().unwrap()).unwrap();
    let keys = SealKeyPair::from_private(&key("private"), &key("public")).unwrap();
    for (client, kat) in [
        ("browser", include_str!("data/hpke_xwing_webcrypto.json")),
        ("android", include_str!("data/hpke_xwing_conscrypt.json")),
        ("ios", include_str!("data/hpke_xwing_cryptokit.json")),
    ] {
        let kat: serde_json::Value = serde_json::from_str(kat).unwrap();
        let field = |name: &str| kat[name].as_str().unwrap();
        let message = hex::decode(field("message")).unwrap();
        let sealed = Sealed { enc: message[..SEAL_ENC_LEN].to_vec(), ciphertext: message[SEAL_ENC_LEN..].to_vec() };
        let plain = keys.open(field("info").as_bytes(), field("aad").as_bytes(), &sealed).unwrap_or_else(|e| panic!("{client}: {e}"));
        assert_eq!(plain.as_slice(), field("plaintext").as_bytes(), "{client}");
        // Under another key id (the AAD) it does not.
        assert!(keys.open(field("info").as_bytes(), b"another-key", &sealed).is_err(), "{client}");
    }
}
