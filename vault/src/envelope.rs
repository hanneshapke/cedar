//! Envelope encryption for single secrets (an API key, a password): each item has a random key of
//! its own, which encrypts its fields, and is itself wrapped under a key-encryption key.
//!
//! Replacing the key-encryption key (a rotated master key, encryption turned on or off) rewrites
//! one small wrapped key per item and no secret itself. An item's key can also be wrapped for
//! more than one recipient, which is what sharing, and items only a device opens, are built on.
//!
//! Everything here is symmetric (XChaCha20-Poly1305 with 256-bit keys), so a quantum computer
//! only halves the key strength (Grover). What is asymmetric is in [`crate::pq`].

use anyhow::{anyhow, bail, Result};
use chacha20poly1305::aead::rand_core::RngCore;
use chacha20poly1305::aead::{Aead, AeadCore, KeyInit, OsRng, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use zeroize::Zeroizing;

/// Names how a key or a field was encrypted, so that another way can be added beside it.
pub const ALG: &str = "xchacha20poly1305";

/// A key-encryption key: it wraps item keys and nothing else.
#[derive(Clone)]
pub struct Kek {
    id: String,
    key: Zeroizing<[u8; 32]>,
}

impl Kek {
    pub fn new(key: &[u8; 32]) -> Self {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC takes a key of any length");
        mac.update(b"cedar-credentials:v1:key-id");
        Self { id: hex::encode(&mac.finalize().into_bytes()[..8]), key: Zeroizing::new(*key) }
    }

    /// Names the key without giving it away: which key a wrapped item key is under.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The key for another purpose, so that what wraps item keys is never used for anything else.
    pub fn derive(&self, purpose: &str) -> Zeroizing<[u8; 32]> {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(self.key.as_ref()).expect("HMAC takes a key of any length");
        mac.update(b"cedar-credentials:v1:derive:");
        mac.update(purpose.as_bytes());
        Zeroizing::new(mac.finalize().into_bytes().into())
    }

    /// `secret` encrypted under this key, bound to `aad` (what it belongs to), so that it opens
    /// nowhere else.
    pub fn wrap(&self, aad: &[u8], secret: &[u8]) -> Result<Wrapped> {
        let (nonce, ciphertext) = seal(&self.key, aad, secret)?;
        Ok(Wrapped { key_id: self.id.clone(), nonce, ciphertext })
    }

    pub fn unwrap(&self, aad: &[u8], wrapped: &Wrapped) -> Result<Zeroizing<Vec<u8>>> {
        if wrapped.key_id != self.id {
            bail!("wrapped under another key");
        }
        open(&self.key, aad, &wrapped.nonce, &wrapped.ciphertext)
    }
}

/// The keys item keys may be wrapped under: new ones go under the first, and the others only
/// open what was wrapped before (an earlier master key, the key from the environment).
#[derive(Clone)]
pub struct Keyring {
    keys: Vec<Kek>,
}

impl Keyring {
    pub fn new(primary: Kek) -> Self {
        Self { keys: vec![primary] }
    }

    /// Also open what is under `key`; a key already there is not added twice.
    pub fn with(mut self, key: Kek) -> Self {
        if !self.keys.iter().any(|k| k.id == key.id) {
            self.keys.push(key);
        }
        self
    }

    pub fn primary(&self) -> &Kek {
        &self.keys[0]
    }

    pub fn get(&self, id: &str) -> Option<&Kek> {
        self.keys.iter().find(|k| k.id == id)
    }

    pub fn wrap(&self, aad: &[u8], secret: &[u8]) -> Result<Wrapped> {
        self.primary().wrap(aad, secret)
    }

    pub fn unwrap(&self, aad: &[u8], wrapped: &Wrapped) -> Result<Zeroizing<Vec<u8>>> {
        self.get(&wrapped.key_id)
            .ok_or_else(|| anyhow!("the key this was encrypted under ({}) is not available", wrapped.key_id))?
            .unwrap(aad, wrapped)
    }
}

/// Something small encrypted under a [`Kek`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wrapped {
    pub key_id: String,
    pub nonce: Vec<u8>,
    pub ciphertext: Vec<u8>,
}

/// The key of one item. Only ever in memory, and wiped when dropped.
#[derive(Clone)]
pub struct ItemKey(Zeroizing<[u8; 32]>);

impl ItemKey {
    pub fn random() -> Self {
        let mut key = Zeroizing::new([0u8; 32]);
        OsRng.fill_bytes(key.as_mut());
        Self(key)
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let mut key = Zeroizing::new([0u8; 32]);
        if bytes.len() != 32 {
            bail!("an item key is 32 bytes");
        }
        key.copy_from_slice(bytes);
        Ok(Self(key))
    }

    pub fn bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// One field's value, with a fresh nonce; `aad` says which item and field it is, so a
    /// ciphertext moved to another row does not open.
    pub fn seal(&self, aad: &[u8], value: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
        seal(&self.0, aad, value)
    }

    pub fn open(&self, aad: &[u8], nonce: &[u8], ciphertext: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        open(&self.0, aad, nonce, ciphertext)
    }
}

fn seal(key: &[u8; 32], aad: &[u8], msg: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
    let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
    let ciphertext = XChaCha20Poly1305::new(key.into()).encrypt(&nonce, Payload { msg, aad }).map_err(|_| anyhow!("encrypting"))?;
    Ok((nonce.to_vec(), ciphertext))
}

fn open(key: &[u8; 32], aad: &[u8], nonce: &[u8], ciphertext: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    if nonce.len() != 24 {
        bail!("a malformed nonce");
    }
    XChaCha20Poly1305::new(key.into())
        .decrypt(XNonce::from_slice(nonce), Payload { msg: ciphertext, aad })
        .map(Zeroizing::new)
        .map_err(|_| anyhow!("this does not decrypt: another key, or it was changed"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_opens_only_with_its_item_key_and_its_place() {
        let key = ItemKey::random();
        let (nonce, ct) = key.seal(b"item-1:password", b"hunter2").unwrap();
        assert_eq!(key.open(b"item-1:password", &nonce, &ct).unwrap().as_slice(), b"hunter2");
        assert!(key.open(b"item-2:password", &nonce, &ct).is_err(), "moved to another item");
        assert!(ItemKey::random().open(b"item-1:password", &nonce, &ct).is_err());
        assert!(!ct.windows(7).any(|w| w == b"hunter2"));
    }

    #[test]
    fn an_item_key_moves_between_key_encryption_keys() {
        let old = Kek::new(&[1; 32]);
        let new = Kek::new(&[2; 32]);
        assert_ne!(old.id(), new.id());
        let item = ItemKey::random();
        let wrapped = old.wrap(b"item-1", item.bytes()).unwrap();
        assert!(new.unwrap(b"item-1", &wrapped).is_err());

        // A keyring whose first key is the new one still opens what the old one wrapped, and
        // wraps under the new one.
        let ring = Keyring::new(new.clone()).with(old.clone()).with(old);
        let opened = ring.unwrap(b"item-1", &wrapped).unwrap();
        assert_eq!(opened.as_slice(), item.bytes());
        let again = ring.wrap(b"item-1", &opened).unwrap();
        assert_eq!(again.key_id, new.id());
        assert!(ring.unwrap(b"item-2", &again).is_err(), "bound to its item");
        assert!(Keyring::new(Kek::new(&[3; 32])).unwrap(b"item-1", &again).is_err());
    }

    #[test]
    fn derived_keys_differ_by_purpose() {
        let kek = Kek::new(&[9; 32]);
        assert_ne!(*kek.derive("audit"), *kek.derive("broker"));
        assert_eq!(*kek.derive("audit"), *Kek::new(&[9; 32]).derive("audit"));
    }
}
