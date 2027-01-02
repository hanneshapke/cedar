//! What Cedar encrypts or signs with a key pair, in a way a quantum computer does not undo.
//!
//! Encryption at rest is symmetric and needs none of this (see [`crate::envelope`]). A key pair is
//! needed where a secret travels, or where somebody has to check something without the key:
//!
//! * [`SealKeyPair`]: a client encrypts a secret to the server's public key before sending it, so
//!   that a recording of the connection (a TLS-terminating proxy, a tunnel whose key exchange is
//!   classical) does not give the secret to whoever breaks that key exchange later. This is HPKE
//!   (RFC 9180, base mode) with the X-Wing KEM, HKDF-SHA256 and AES-256-GCM. X-Wing combines
//!   ML-KEM-768 (FIPS 203) with X25519, and is as strong as the stronger of the two.
//! * [`SignKeyPair`]: the server signs checkpoints of its audit log, with ML-DSA-65 (FIPS 204) and
//!   Ed25519 together. A signature counts only if both are right.
//!
//! The primitives are AWS-LC's. The public key, the encapsulation and the shared secret are
//! X-Wing's (draft-connolly-cfrg-xwing-kem), so any X-Wing implementation can seal to a key from
//! here. Only the private key is kept differently: as ML-KEM's own decapsulation key and the
//! X25519 scalar, rather than the 32-byte seed X-Wing expands them from, which AWS-LC's API does
//! not generate a key pair from.

use anyhow::{anyhow, bail, Result};
use aws_lc_rs::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use aws_lc_rs::agreement::{self, UnparsedPublicKey, X25519};
use aws_lc_rs::encoding::AsBigEndian;
use aws_lc_rs::kem::{DecapsulationKey, EncapsulationKey, ML_KEM_768};
use aws_lc_rs::signature::{self, Ed25519KeyPair, KeyPair, PqdsaKeyPair};
use aws_lc_rs::{digest, rand};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use zeroize::Zeroizing;

/// Names the sealing scheme, for clients to check before they use a key.
pub const SEAL_ALG: &str = "hpke-xwing-hkdfsha256-aes256gcm";
/// Names the signature scheme.
pub const SIGN_ALG: &str = "mldsa65-ed25519";

const MLKEM_PUBLIC: usize = 1184;
const MLKEM_PRIVATE: usize = 2400;
const MLKEM_CIPHERTEXT: usize = 1088;
const X25519_LEN: usize = 32;
/// An X-Wing public key: ML-KEM-768's, then X25519's.
pub const SEAL_PUBLIC_LEN: usize = MLKEM_PUBLIC + X25519_LEN;
/// An X-Wing encapsulation: ML-KEM-768's ciphertext, then an ephemeral X25519 public key.
pub const SEAL_ENC_LEN: usize = MLKEM_CIPHERTEXT + X25519_LEN;
const SEAL_PRIVATE_LEN: usize = MLKEM_PRIVATE + X25519_LEN;
/// `\.//^\`, which ends what X-Wing hashes into its shared secret.
const XWING_LABEL: &[u8] = b"\\.//^\\";

/// HPKE's identifiers of X-Wing, HKDF-SHA256 and AES-256-GCM.
const KEM_ID: u16 = 0x647a;
const KDF_ID: u16 = 0x0001;
const AEAD_ID: u16 = 0x0002;

const MLDSA_SEED: usize = 32;
const MLDSA_PUBLIC: usize = 1952;
const MLDSA_SIGNATURE: usize = 3309;
const ED25519_SEED: usize = 32;
const ED25519_PUBLIC: usize = 32;
const ED25519_SIGNATURE: usize = 64;
pub const SIGN_PUBLIC_LEN: usize = MLDSA_PUBLIC + ED25519_PUBLIC;
pub const SIGNATURE_LEN: usize = MLDSA_SIGNATURE + ED25519_SIGNATURE;
/// What is signed is never a bare message: a signature made here means nothing elsewhere.
const SIGN_CONTEXT: &[u8] = b"cedar-vault:v1:signature:";

/// A message sealed to a [`SealKeyPair`]'s public key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sealed {
    /// The encapsulation ([`SEAL_ENC_LEN`] bytes): what the receiver derives the key from.
    pub enc: Vec<u8>,
    pub ciphertext: Vec<u8>,
}

/// The key pair secrets are sealed to.
pub struct SealKeyPair {
    mlkem: DecapsulationKey,
    x25519: agreement::PrivateKey,
    public: Vec<u8>,
}

impl SealKeyPair {
    pub fn generate() -> Result<Self> {
        let mlkem = DecapsulationKey::generate(&ML_KEM_768).map_err(|_| anyhow!("generating an ML-KEM key"))?;
        let x25519 = agreement::PrivateKey::generate(&X25519).map_err(|_| anyhow!("generating an X25519 key"))?;
        let mut public = mlkem
            .encapsulation_key()
            .and_then(|k| k.key_bytes())
            .map_err(|_| anyhow!("reading the ML-KEM public key"))?
            .as_ref()
            .to_vec();
        public.extend_from_slice(x25519.compute_public_key().map_err(|_| anyhow!("reading the X25519 public key"))?.as_ref());
        Ok(Self { mlkem, x25519, public })
    }

    /// What clients seal to ([`SEAL_PUBLIC_LEN`] bytes, an X-Wing public key).
    pub fn public(&self) -> &[u8] {
        &self.public
    }

    /// The private key, to keep encrypted; [`Self::from_private`] takes it back with the public key.
    pub fn private(&self) -> Result<Zeroizing<Vec<u8>>> {
        let mut out = Zeroizing::new(Vec::with_capacity(SEAL_PRIVATE_LEN));
        out.extend_from_slice(self.mlkem.key_bytes().map_err(|_| anyhow!("reading the ML-KEM private key"))?.as_ref());
        let scalar: aws_lc_rs::encoding::Curve25519SeedBin = self.x25519.as_be_bytes().map_err(|_| anyhow!("reading the X25519 private key"))?;
        out.extend_from_slice(scalar.as_ref());
        Ok(out)
    }

    pub fn from_private(private: &[u8], public: &[u8]) -> Result<Self> {
        if private.len() != SEAL_PRIVATE_LEN || public.len() != SEAL_PUBLIC_LEN {
            bail!("a sealing key of the wrong length");
        }
        let mlkem = DecapsulationKey::new(&ML_KEM_768, &private[..MLKEM_PRIVATE]).map_err(|_| anyhow!("not an ML-KEM private key"))?;
        let x25519 = agreement::PrivateKey::from_private_key(&X25519, &private[MLKEM_PRIVATE..]).map_err(|_| anyhow!("not an X25519 private key"))?;
        let own = x25519.compute_public_key().map_err(|_| anyhow!("reading the X25519 public key"))?;
        if own.as_ref() != &public[MLKEM_PUBLIC..] {
            bail!("the private and the public sealing key do not belong together");
        }
        Ok(Self { mlkem, x25519, public: public.to_vec() })
    }

    /// What was sealed to this key with the same `info` (what the message is for) and `aad`.
    pub fn open(&self, info: &[u8], aad: &[u8], sealed: &Sealed) -> Result<Zeroizing<Vec<u8>>> {
        if sealed.enc.len() != SEAL_ENC_LEN {
            bail!("a sealed message's encapsulation is {SEAL_ENC_LEN} bytes");
        }
        let (ct_m, ct_x) = sealed.enc.split_at(MLKEM_CIPHERTEXT);
        let ss_m = self.mlkem.decapsulate(ct_m.into()).map_err(|_| anyhow!("this was not sealed to this key"))?;
        let ss_x = agreement::agree(&self.x25519, UnparsedPublicKey::new(&X25519, ct_x), (), |ss| Ok(Zeroizing::new(ss.to_vec())))
            .map_err(|()| anyhow!("this was not sealed to this key"))?;
        let shared = combine(ss_m.as_ref(), &ss_x, ct_x, &self.public[MLKEM_PUBLIC..]);
        let (key, nonce) = key_schedule(&shared, info);
        let mut buffer = Zeroizing::new(sealed.ciphertext.clone());
        let plain_len = aead(&key)?
            .open_in_place(Nonce::assume_unique_for_key(nonce), Aad::from(aad), buffer.as_mut_slice())
            .map_err(|_| anyhow!("this was not sealed to this key, or it was changed on the way"))?
            .len();
        buffer.truncate(plain_len);
        Ok(buffer)
    }
}

/// `message` for whoever holds the private key of `public`, as a client does it. `info` says what
/// the message is for and `aad` what it belongs to; the receiver has to name both the same.
pub fn seal(public: &[u8], info: &[u8], aad: &[u8], message: &[u8]) -> Result<Sealed> {
    if public.len() != SEAL_PUBLIC_LEN {
        bail!("a sealing key is {SEAL_PUBLIC_LEN} bytes");
    }
    let (pk_m, pk_x) = public.split_at(MLKEM_PUBLIC);
    let (ct_m, ss_m) = EncapsulationKey::new(&ML_KEM_768, pk_m)
        .map_err(|_| anyhow!("not an ML-KEM public key"))?
        .encapsulate()
        .map_err(|_| anyhow!("not an ML-KEM public key"))?;
    let ephemeral = agreement::PrivateKey::generate(&X25519).map_err(|_| anyhow!("generating an X25519 key"))?;
    let ct_x = ephemeral.compute_public_key().map_err(|_| anyhow!("reading the X25519 public key"))?;
    let ss_x = agreement::agree(&ephemeral, UnparsedPublicKey::new(&X25519, pk_x), (), |ss| Ok(Zeroizing::new(ss.to_vec())))
        .map_err(|()| anyhow!("not an X25519 public key"))?;
    let shared = combine(ss_m.as_ref(), &ss_x, ct_x.as_ref(), pk_x);
    let (key, nonce) = key_schedule(&shared, info);
    let mut ciphertext = message.to_vec();
    aead(&key)?
        .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(aad), &mut ciphertext)
        .map_err(|_| anyhow!("encrypting"))?;
    let mut enc = ct_m.as_ref().to_vec();
    enc.extend_from_slice(ct_x.as_ref());
    Ok(Sealed { enc, ciphertext })
}

/// X-Wing's shared secret: SHA3-256 over both shared secrets, the X25519 encapsulation and the
/// receiver's X25519 public key. (ML-KEM binds its own ciphertext and public key already.)
fn combine(ss_m: &[u8], ss_x: &[u8], ct_x: &[u8], pk_x: &[u8]) -> Zeroizing<[u8; 32]> {
    let mut ctx = digest::Context::new(&digest::SHA3_256);
    for part in [ss_m, ss_x, ct_x, pk_x, XWING_LABEL] {
        ctx.update(part);
    }
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(ctx.finish().as_ref());
    out
}

fn aead(key: &[u8; 32]) -> Result<LessSafeKey> {
    Ok(LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).map_err(|_| anyhow!("an AES key of the wrong length"))?))
}

fn suite_id() -> [u8; 10] {
    let mut id = *b"HPKE\0\0\0\0\0\0";
    id[4..6].copy_from_slice(&KEM_ID.to_be_bytes());
    id[6..8].copy_from_slice(&KDF_ID.to_be_bytes());
    id[8..10].copy_from_slice(&AEAD_ID.to_be_bytes());
    id
}

fn hmac(key: &[u8], parts: &[&[u8]]) -> Zeroizing<[u8; 32]> {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC takes a key of any length");
    for part in parts {
        mac.update(part);
    }
    Zeroizing::new(mac.finalize().into_bytes().into())
}

/// RFC 9180's `LabeledExtract`.
fn labeled_extract(salt: &[u8], label: &[u8], ikm: &[u8]) -> Zeroizing<[u8; 32]> {
    hmac(salt, &[b"HPKE-v1", &suite_id(), label, ikm])
}

/// RFC 9180's `LabeledExpand`, for the at most 32 bytes asked for here (one block of HKDF).
fn labeled_expand(prk: &[u8; 32], label: &[u8], info: &[u8], len: u16) -> Zeroizing<[u8; 32]> {
    debug_assert!(len <= 32);
    hmac(prk, &[&len.to_be_bytes(), b"HPKE-v1", &suite_id(), label, info, &[1]])
}

/// RFC 9180's `KeySchedule` in base mode (no pre-shared key): the key and the nonce of the one
/// message a sender seals.
fn key_schedule(shared: &[u8; 32], info: &[u8]) -> (Zeroizing<[u8; 32]>, [u8; 12]) {
    let psk_id_hash = labeled_extract(b"", b"psk_id_hash", b"");
    let info_hash = labeled_extract(b"", b"info_hash", info);
    let mut context = vec![0u8];
    context.extend_from_slice(psk_id_hash.as_ref());
    context.extend_from_slice(info_hash.as_ref());
    let secret = labeled_extract(shared, b"secret", b"");
    let key = labeled_expand(&secret, b"key", &context, 32);
    let mut nonce = [0u8; 12];
    nonce.copy_from_slice(&labeled_expand(&secret, b"base_nonce", &context, 12)[..12]);
    (key, nonce)
}

/// The key pair the server signs with: ML-DSA-65 and Ed25519, both on every signature.
pub struct SignKeyPair {
    mldsa: PqdsaKeyPair,
    ed25519: Ed25519KeyPair,
    seeds: Zeroizing<Vec<u8>>,
}

impl SignKeyPair {
    pub fn generate() -> Result<Self> {
        let mut seeds = Zeroizing::new(vec![0u8; MLDSA_SEED + ED25519_SEED]);
        rand::fill(seeds.as_mut_slice()).map_err(|_| anyhow!("no randomness"))?;
        Self::from_private(&seeds)
    }

    /// The private key (two seeds), to keep encrypted.
    pub fn private(&self) -> &[u8] {
        &self.seeds
    }

    pub fn from_private(seeds: &[u8]) -> Result<Self> {
        if seeds.len() != MLDSA_SEED + ED25519_SEED {
            bail!("a signing key of the wrong length");
        }
        let mldsa = PqdsaKeyPair::from_seed(&signature::ML_DSA_65_SIGNING, &seeds[..MLDSA_SEED]).map_err(|_| anyhow!("not an ML-DSA seed"))?;
        let ed25519 = Ed25519KeyPair::from_seed_unchecked(&seeds[MLDSA_SEED..]).map_err(|_| anyhow!("not an Ed25519 seed"))?;
        Ok(Self { mldsa, ed25519, seeds: Zeroizing::new(seeds.to_vec()) })
    }

    /// What signatures are checked with ([`SIGN_PUBLIC_LEN`] bytes): ML-DSA's key, then Ed25519's.
    pub fn public(&self) -> Vec<u8> {
        let mut public = self.mldsa.public_key().as_ref().to_vec();
        public.extend_from_slice(self.ed25519.public_key().as_ref());
        public
    }

    /// [`SIGNATURE_LEN`] bytes: ML-DSA's signature, then Ed25519's.
    pub fn sign(&self, message: &[u8]) -> Result<Vec<u8>> {
        let message = [SIGN_CONTEXT, message].concat();
        let mut out = vec![0u8; MLDSA_SIGNATURE];
        let n = self.mldsa.sign(&message, &mut out).map_err(|_| anyhow!("signing"))?;
        out.truncate(n);
        out.extend_from_slice(self.ed25519.sign(&message).as_ref());
        Ok(out)
    }
}

/// Whether `signature` is `message` signed by the holder of `public`: both halves have to be right.
pub fn verify(public: &[u8], message: &[u8], signature: &[u8]) -> bool {
    if public.len() != SIGN_PUBLIC_LEN || signature.len() != SIGNATURE_LEN {
        return false;
    }
    let message = [SIGN_CONTEXT, message].concat();
    let (pk_m, pk_e) = public.split_at(MLDSA_PUBLIC);
    let (sig_m, sig_e) = signature.split_at(MLDSA_SIGNATURE);
    let mldsa = signature::UnparsedPublicKey::new(&signature::ML_DSA_65, pk_m).verify(&message, sig_m).is_ok();
    let ed25519 = signature::UnparsedPublicKey::new(&signature::ED25519, pk_e).verify(&message, sig_e).is_ok();
    mldsa & ed25519
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_sealed_opens_only_with_the_key_and_the_same_context() {
        let keys = SealKeyPair::generate().unwrap();
        assert_eq!(keys.public().len(), SEAL_PUBLIC_LEN);
        let sealed = seal(keys.public(), b"cedar credential", b"owner-1", b"s3cret value").unwrap();
        assert_eq!(sealed.enc.len(), SEAL_ENC_LEN);
        assert!(!sealed.ciphertext.windows(6).any(|w| w == b"s3cret"));
        assert_eq!(keys.open(b"cedar credential", b"owner-1", &sealed).unwrap().as_slice(), b"s3cret value");

        assert!(keys.open(b"something else", b"owner-1", &sealed).is_err(), "another purpose");
        assert!(keys.open(b"cedar credential", b"owner-2", &sealed).is_err(), "another owner");
        assert!(SealKeyPair::generate().unwrap().open(b"cedar credential", b"owner-1", &sealed).is_err(), "another key");

        // Either half of the encapsulation changed: nothing opens.
        for at in [0, SEAL_ENC_LEN - 1] {
            let mut changed = sealed.clone();
            changed.enc[at] ^= 1;
            assert!(keys.open(b"cedar credential", b"owner-1", &changed).is_err(), "byte {at}");
        }
        let mut changed = sealed.clone();
        changed.ciphertext[0] ^= 1;
        assert!(keys.open(b"cedar credential", b"owner-1", &changed).is_err());
    }

    #[test]
    fn a_sealing_key_survives_being_stored() {
        let keys = SealKeyPair::generate().unwrap();
        let sealed = seal(keys.public(), b"i", b"", b"kept").unwrap();
        let private = keys.private().unwrap();
        let back = SealKeyPair::from_private(&private, keys.public()).unwrap();
        assert_eq!(back.open(b"i", b"", &sealed).unwrap().as_slice(), b"kept");
        // And seals made after it was restored open too.
        let sealed = seal(back.public(), b"i", b"", b"later").unwrap();
        assert_eq!(back.open(b"i", b"", &sealed).unwrap().as_slice(), b"later");

        let other = SealKeyPair::generate().unwrap();
        assert!(SealKeyPair::from_private(&private, other.public()).is_err(), "a public key of another pair");
        assert!(SealKeyPair::from_private(&private[1..], keys.public()).is_err());
    }

    #[test]
    fn the_key_schedule_is_hpkes() {
        // RFC 9180's suite identifier for X-Wing, HKDF-SHA256 and AES-256-GCM.
        assert_eq!(hex::encode(suite_id()), "48504b45647a00010002");
        // The same shared secret and info give the same key; another info, another key.
        let (k1, n1) = key_schedule(&[7; 32], b"a");
        let (k2, n2) = key_schedule(&[7; 32], b"a");
        let (k3, _) = key_schedule(&[7; 32], b"b");
        assert_eq!((*k1, n1), (*k2, n2));
        assert_ne!(*k1, *k3);
    }

    #[test]
    fn a_signature_needs_both_halves() {
        let keys = SignKeyPair::generate().unwrap();
        let public = keys.public();
        assert_eq!(public.len(), SIGN_PUBLIC_LEN);
        let sig = keys.sign(b"checkpoint 12").unwrap();
        assert_eq!(sig.len(), SIGNATURE_LEN);
        assert!(verify(&public, b"checkpoint 12", &sig));
        assert!(!verify(&public, b"checkpoint 13", &sig));
        assert!(!verify(&SignKeyPair::generate().unwrap().public(), b"checkpoint 12", &sig));

        // Break one half at a time: the other being right is not enough.
        let mut broken = sig.clone();
        broken[0] ^= 1;
        assert!(!verify(&public, b"checkpoint 12", &broken), "ML-DSA half");
        let mut broken = sig.clone();
        *broken.last_mut().unwrap() ^= 1;
        assert!(!verify(&public, b"checkpoint 12", &broken), "Ed25519 half");

        // The key comes back from its seeds.
        let back = SignKeyPair::from_private(keys.private()).unwrap();
        assert_eq!(back.public(), public);
        assert!(verify(&public, b"x", &back.sign(b"x").unwrap()));
    }
}
