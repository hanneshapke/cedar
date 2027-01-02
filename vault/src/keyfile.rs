//! The key file: a random master key, wrapped once per credential that opens it.
//!
//! Every slot wraps the same 32-byte master key with XChaCha20-Poly1305. A password slot derives
//! its wrapping key with Argon2id; the recovery key and device keys are 256 random bits already,
//! so theirs is one HMAC-SHA256. Changing the password rewrites one slot and re-encrypts no data, so
//! an old copy of the file still opens everything with the old password. [`Vault::rotate`] ends
//! that: a new master key, with the old keys kept under it until the data has moved.
//! Everything here is symmetric, so a quantum computer only halves the key strength (Grover).

use anyhow::{anyhow, bail, Context, Result};
use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, AeadCore, KeyInit, OsRng, Payload};
use chacha20poly1305::aead::rand_core::RngCore;
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use zeroize::{Zeroize, Zeroizing};

/// The shortest password accepted. Length is what makes one hard to guess.
pub const MIN_PASSWORD_CHARS: usize = 8;
const MAX_PASSWORD_BYTES: usize = 1024;
const MAX_DEVICES: usize = 32;
const VERSION: u32 = 1;
/// While keys from before a rotation are in the file: a Cedar that doesn't know of them would not
/// find the data's key, and must not open it.
const VERSION_ROTATING: u32 = 2;
const PASSWORD_SLOT: &str = "password";
const RECOVERY_SLOT: &str = "recovery";

/// The key everything is encrypted under. Only ever in memory, and wiped when dropped.
#[derive(Clone)]
pub struct MasterKey(Zeroizing<[u8; 32]>);

impl MasterKey {
    fn random() -> Self {
        let mut key = Zeroizing::new([0u8; 32]);
        OsRng.fill_bytes(key.as_mut());
        Self(key)
    }

    /// The key of one database (`purpose` names which), so a key handed to another process opens
    /// only that process's database.
    pub fn db_key(&self, purpose: &str) -> DbKey {
        DbKey(Zeroizing::new(hmac(self.0.as_ref(), &[b"cedar-vault:v1:", purpose.as_bytes()])))
    }

    fn mac(&self) -> Hmac<Sha256> {
        <Hmac<Sha256> as Mac>::new_from_slice(self.0.as_ref()).expect("HMAC takes a key of any length")
    }
}

/// A database's key (see [`MasterKey::db_key`]).
#[derive(Clone)]
pub struct DbKey(Zeroizing<[u8; 32]>);

impl DbKey {
    /// The key itself, for a cipher that takes it raw ([`crate::stream`]).
    pub fn bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn to_hex(&self) -> Zeroizing<String> {
        Zeroizing::new(hex::encode(self.0.as_ref()))
    }

    /// Names the key without giving it away, to notice that another one is in force.
    pub fn id(&self) -> String {
        hex::encode(&hmac(self.0.as_ref(), &[b"cedar-vault:v1:key-id"])[..16])
    }

    /// What cedar leaves behind when it turns encryption off, for a server that holds this key (the
    /// chat in front): only who had the key could say it, so "encryption is off" with this is true,
    /// and without it may come from another cedar, or from something else at its address.
    pub fn off_proof(&self) -> String {
        hex::encode(self.off_mac().finalize().into_bytes())
    }

    pub fn is_off_proof(&self, proof: &str) -> bool {
        hex::decode(proof).is_ok_and(|proof| self.off_mac().verify_slice(&proof).is_ok())
    }

    fn off_mac(&self) -> Hmac<Sha256> {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(self.0.as_ref()).expect("HMAC takes a key of any length");
        mac.update(b"cedar-vault:v1:encryption-is-off");
        mac
    }

    pub fn from_hex(text: &str) -> Result<Self> {
        let mut bytes = Zeroizing::new([0u8; 32]);
        hex::decode_to_slice(text.trim(), bytes.as_mut()).map_err(|_| anyhow!("a database key is 64 hex characters"))?;
        Ok(Self(bytes))
    }
}

/// What a person or a device presents to unlock.
pub enum Credential {
    Password(String),
    /// As [`Vault::create`] showed it; dashes, spaces and letter case don't matter.
    Recovery(String),
    /// A device enrolled with [`Vault::add_device`]: its id and the secret it was given.
    Device { id: String, secret: String },
}

impl Drop for Credential {
    fn drop(&mut self) {
        match self {
            Credential::Password(s) | Credential::Recovery(s) => s.zeroize(),
            Credential::Device { secret, .. } => secret.zeroize(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum UnlockError {
    /// The password, recovery key or device key opens nothing (or the device was removed).
    #[error("that password or key does not unlock Cedar")]
    Wrong,
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

/// How hard a password is made to guess. The defaults follow OWASP's Argon2id advice with room
/// to spare; tests use small ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdfParams {
    pub m_kib: u32,
    pub t: u32,
    pub p: u32,
}

impl Default for KdfParams {
    fn default() -> Self {
        Self { m_kib: 64 * 1024, t: 3, p: 1 }
    }
}

impl KdfParams {
    /// Small enough for tests, never for a real password.
    pub fn for_tests() -> Self {
        Self { m_kib: 64, t: 1, p: 1 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Password,
    Recovery,
    Device,
}

impl Kind {
    fn as_str(&self) -> &'static str {
        match self {
            Kind::Password => "password",
            Kind::Recovery => "recovery",
            Kind::Device => "device",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Slot {
    id: String,
    kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    created_at: u64,
    /// Present on a password slot only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    argon2id: Option<KdfParams>,
    salt: String,
    nonce: String,
    wrapped: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct KeyFile {
    version: u32,
    created_at: u64,
    slots: Vec<Slot>,
    /// The databases that may still be plain, by purpose, each with a MAC under the master key (see
    /// [`Vault::may_be_plain`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    may_be_plain: BTreeMap<String, String>,
    /// The keys data was encrypted under before the master key was rotated, by purpose, oldest
    /// first, each wrapped under the master key. They go once that data has moved to the new key.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    previous: BTreeMap<String, Vec<Wrapped>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Wrapped {
    nonce: String,
    wrapped: String,
}

/// An enrolled device, as listed in Settings.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub created_at: u64,
}

/// The key file, loaded. Changes are written back at once.
#[derive(Clone)]
pub struct Vault {
    path: PathBuf,
    file: KeyFile,
    kdf: KdfParams,
}

impl Vault {
    /// The key file, or `None` when there is none (nothing is encrypted).
    pub fn load(path: &Path) -> Result<Option<Self>> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).with_context(|| format!("reading the key file {}", path.display())),
        };
        let file: KeyFile = serde_json::from_str(&text).with_context(|| format!("the key file {} is damaged", path.display()))?;
        if ![VERSION, VERSION_ROTATING].contains(&file.version) {
            bail!("the key file {} is version {}, which this Cedar does not know; update Cedar", path.display(), file.version);
        }
        Ok(Some(Self { path: path.to_path_buf(), file, kdf: KdfParams::default() }))
    }

    /// Make the key file, with a fresh master key that `password` opens. Returns the recovery
    /// key to show once: `recovery` if given (another server's, so one key recovers both), else
    /// a new one. Fails if the file is already there.
    pub fn create(path: &Path, password: &str, recovery: Option<&str>, kdf: KdfParams) -> Result<(Self, MasterKey, String)> {
        check_password(password)?;
        if path.exists() {
            bail!("{} is already there", path.display());
        }
        let master = MasterKey::random();
        let mut recovery_bytes = Zeroizing::new([0u8; 32]);
        match recovery {
            Some(text) => *recovery_bytes = *parse_recovery(text).ok_or_else(|| anyhow!("that is not a recovery key"))?,
            None => OsRng.fill_bytes(recovery_bytes.as_mut()),
        }
        let now = now();
        let mut vault = Self { path: path.to_path_buf(), file: KeyFile { version: VERSION, created_at: now, slots: Vec::new(), may_be_plain: BTreeMap::new(), previous: BTreeMap::new() }, kdf };
        vault.file.slots.push(password_slot(&master, password, kdf)?);
        vault.file.slots.push(random_key_slot(&master, RECOVERY_SLOT, Kind::Recovery, None, recovery_bytes.as_ref())?);
        // Encryption is only being turned on: neither database is encrypted yet.
        for purpose in [crate::CEDAR_DB, crate::CHAT_DB] {
            vault.file.may_be_plain.insert(purpose.into(), plain_mark(&master, purpose));
        }
        vault.save()?;
        Ok((vault, master, format_recovery(&recovery_bytes)))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Argon2id parameters for the password slots written from here on (tests lower them).
    pub fn set_kdf(&mut self, kdf: KdfParams) {
        self.kdf = kdf;
    }

    /// The master key, if `credential` opens a slot. A password costs one Argon2id run (tens of
    /// megabytes, a good part of a second), so call it off the async threads and one at a time.
    pub fn unlock(&self, credential: &Credential) -> Result<MasterKey, UnlockError> {
        let (slot, kek) = match credential {
            Credential::Password(password) => {
                let slot = self.slot(PASSWORD_SLOT).ok_or(UnlockError::Wrong)?;
                let params = slot.argon2id.ok_or_else(|| anyhow!("the password slot has no parameters"))?;
                if password.len() > MAX_PASSWORD_BYTES {
                    return Err(UnlockError::Wrong);
                }
                (slot, password_kek(password, &unhex(&slot.salt)?, params)?)
            }
            Credential::Recovery(text) => {
                let slot = self.slot(RECOVERY_SLOT).ok_or(UnlockError::Wrong)?;
                let secret = parse_recovery(text).ok_or(UnlockError::Wrong)?;
                (slot, random_kek(secret.as_ref(), &unhex(&slot.salt)?))
            }
            Credential::Device { id, secret } => {
                let slot = self.file.slots.iter().find(|s| s.kind == Kind::Device && s.id == *id).ok_or(UnlockError::Wrong)?;
                let mut bytes = Zeroizing::new([0u8; 32]);
                hex::decode_to_slice(secret.trim(), bytes.as_mut()).map_err(|_| UnlockError::Wrong)?;
                (slot, random_kek(bytes.as_ref(), &unhex(&slot.salt)?))
            }
        };
        unwrap_key(slot, &kek).ok_or(UnlockError::Wrong)
    }

    /// Replace the password. The caller has the master key, so has already unlocked.
    pub fn set_password(&mut self, master: &MasterKey, password: &str) -> Result<()> {
        check_password(password)?;
        let slot = password_slot(master, password, self.kdf)?;
        self.file.slots.retain(|s| s.id != PASSWORD_SLOT);
        self.file.slots.insert(0, slot);
        self.save()
    }

    /// Replace the master key, so that nothing from before opens what is encrypted from here on:
    /// not the password or the recovery key with an old copy of this file, nor an enrolled device
    /// (they all go; their secrets aren't here to wrap the new key with). `password` opens the new
    /// one, and may be the old one. Returns it with the new recovery key, to show once.
    ///
    /// The data itself is still under the old keys, which are kept under the new one until it has
    /// moved: see [`Vault::previous_keys`].
    pub fn rotate(&mut self, master: &MasterKey, password: &str) -> Result<(MasterKey, String)> {
        check_password(password)?;
        let next = MasterKey::random();
        let mut recovery = Zeroizing::new([0u8; 32]);
        OsRng.fill_bytes(recovery.as_mut());
        let mut file = KeyFile { version: VERSION, created_at: now(), slots: Vec::new(), may_be_plain: BTreeMap::new(), previous: BTreeMap::new() };
        file.slots.push(password_slot(&next, password, self.kdf)?);
        file.slots.push(random_key_slot(&next, RECOVERY_SLOT, Kind::Recovery, None, recovery.as_ref())?);
        for purpose in [crate::CEDAR_DB, crate::CHAT_DB, crate::WORKSPACES, crate::CREDENTIALS] {
            // What an earlier rotation has not moved yet needs its key still.
            let mut keys = self.previous_keys(master, purpose)?;
            keys.push(master.db_key(purpose));
            let keys = keys.iter().map(|key| wrap_previous(&next, purpose, key)).collect::<Result<_>>()?;
            file.previous.insert(purpose.into(), keys);
            if self.may_be_plain(master, purpose) {
                file.may_be_plain.insert(purpose.into(), plain_mark(&next, purpose));
            }
        }
        let mut vault = Self { path: self.path.clone(), file, kdf: self.kdf };
        vault.save()?;
        *self = vault;
        Ok((next, format_recovery(&recovery)))
    }

    /// The keys that data of `purpose` may still be encrypted under since a rotation, oldest first.
    pub fn previous_keys(&self, master: &MasterKey, purpose: &str) -> Result<Vec<DbKey>> {
        let keys = self.file.previous.get(purpose).map(Vec::as_slice).unwrap_or_default();
        keys.iter().map(|w| unwrap_previous(master, purpose, w).ok_or_else(|| anyhow!("the key file is damaged: an earlier key in it does not open"))).collect()
    }

    /// All data of `purpose` is under the current key. Writes the file only if this changes it.
    pub fn forget_previous_keys(&mut self, purpose: &str) -> Result<()> {
        if self.file.previous.remove(purpose).is_none() {
            return Ok(());
        }
        self.save()
    }

    /// Whether the database of `purpose` may be found plain, and is then to be encrypted: true from
    /// the moment encryption is turned on until that is done, and while it is being turned off.
    /// At any other time a plain database is not the one that was encrypted, but one somebody put
    /// in its place. The mark can't be made without the master key, and a key file from before
    /// there were marks has none, so what is missing or changed means no.
    pub fn may_be_plain(&self, master: &MasterKey, purpose: &str) -> bool {
        let Some(mark) = self.file.may_be_plain.get(purpose).and_then(|m| hex::decode(m).ok()) else { return false };
        let mut mac = master.mac();
        mac.update(PLAIN_MARK);
        mac.update(purpose.as_bytes());
        mac.verify_slice(&mark).is_ok()
    }

    /// See [`Vault::may_be_plain`]. Writes the file only if this changes it.
    pub fn set_may_be_plain(&mut self, master: &MasterKey, purpose: &str, may: bool) -> Result<()> {
        if may {
            if self.may_be_plain(master, purpose) {
                return Ok(());
            }
            self.file.may_be_plain.insert(purpose.into(), plain_mark(master, purpose));
        } else if self.file.may_be_plain.remove(purpose).is_none() {
            return Ok(());
        }
        self.save()
    }

    /// Enroll a device: returns its id and the secret only it keeps (behind Face ID, say).
    pub fn add_device(&mut self, master: &MasterKey, name: &str) -> Result<(String, String)> {
        if self.devices().len() >= MAX_DEVICES {
            bail!("no more than {MAX_DEVICES} devices can unlock Cedar; remove one first");
        }
        let id = uuid::Uuid::new_v4().to_string();
        let mut secret = Zeroizing::new([0u8; 32]);
        OsRng.fill_bytes(secret.as_mut());
        let name: String = name.trim().chars().filter(|c| !c.is_control()).take(80).collect();
        let name = if name.is_empty() { "Device".to_string() } else { name };
        self.file.slots.push(random_key_slot(master, &id, Kind::Device, Some(name), secret.as_ref())?);
        self.save()?;
        Ok((id, hex::encode(secret.as_ref())))
    }

    /// Whether there was such a device. Its secret opens nothing from now on.
    pub fn remove_device(&mut self, id: &str) -> Result<bool> {
        let before = self.file.slots.len();
        self.file.slots.retain(|s| !(s.kind == Kind::Device && s.id == id));
        if self.file.slots.len() == before {
            return Ok(false);
        }
        self.save()?;
        Ok(true)
    }

    pub fn devices(&self) -> Vec<DeviceInfo> {
        self.file
            .slots
            .iter()
            .filter(|s| s.kind == Kind::Device)
            .map(|s| DeviceInfo { id: s.id.clone(), name: s.name.clone().unwrap_or_default(), created_at: s.created_at })
            .collect()
    }

    /// Remove the key file. Whatever is still encrypted under its master key is lost with it.
    pub fn delete(self) -> Result<()> {
        std::fs::remove_file(&self.path).with_context(|| format!("removing the key file {}", self.path.display()))
    }

    fn slot(&self, id: &str) -> Option<&Slot> {
        self.file.slots.iter().find(|s| s.id == id)
    }

    /// Written beside itself and renamed into place, so a crash leaves the old file or the new.
    fn save(&mut self) -> Result<()> {
        self.file.version = if self.file.previous.is_empty() { VERSION } else { VERSION_ROTATING };
        let text = serde_json::to_string_pretty(&self.file)?;
        let tmp = self.path.with_extension("keys.tmp");
        write_private(&tmp, text.as_bytes()).with_context(|| format!("writing the key file {}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path).with_context(|| format!("writing the key file {}", self.path.display()))?;
        Ok(())
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

fn check_password(password: &str) -> Result<()> {
    if password.chars().count() < MIN_PASSWORD_CHARS {
        bail!("the password needs at least {MIN_PASSWORD_CHARS} characters");
    }
    if password.len() > MAX_PASSWORD_BYTES {
        bail!("the password is too long");
    }
    Ok(())
}

fn password_slot(master: &MasterKey, password: &str, kdf: KdfParams) -> Result<Slot> {
    let mut salt = [0u8; 16];
    OsRng.fill_bytes(&mut salt);
    let kek = password_kek(password, &salt, kdf)?;
    let mut slot = wrap_key(master, PASSWORD_SLOT, Kind::Password, None, &salt, &kek)?;
    slot.argon2id = Some(kdf);
    Ok(slot)
}

fn random_key_slot(master: &MasterKey, id: &str, kind: Kind, name: Option<String>, secret: &[u8]) -> Result<Slot> {
    let mut salt = [0u8; 16];
    OsRng.fill_bytes(&mut salt);
    wrap_key(master, id, kind, name, &salt, &random_kek(secret, &salt))
}

fn password_kek(password: &str, salt: &[u8], kdf: KdfParams) -> Result<Zeroizing<[u8; 32]>> {
    let params = Params::new(kdf.m_kib, kdf.t, kdf.p, Some(32)).map_err(|e| anyhow!("the key file's Argon2id parameters are invalid: {e}"))?;
    let mut out = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, out.as_mut())
        .map_err(|e| anyhow!("deriving the key from the password: {e}"))?;
    Ok(out)
}

/// The wrapping key for a secret that is 256 random bits already: no stretching needed.
fn random_kek(secret: &[u8], salt: &[u8]) -> Zeroizing<[u8; 32]> {
    Zeroizing::new(hmac(secret, &[b"cedar-vault:v1:kek:", salt]))
}

fn previous_aad(purpose: &str) -> Vec<u8> {
    format!("cedar-vault:v1:previous:{purpose}").into_bytes()
}

fn wrap_previous(master: &MasterKey, purpose: &str, key: &DbKey) -> Result<Wrapped> {
    let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
    let wrapped = XChaCha20Poly1305::new(master.db_key("previous-keys").bytes().into())
        .encrypt(&nonce, Payload { msg: key.bytes(), aad: &previous_aad(purpose) })
        .map_err(|_| anyhow!("wrapping an earlier key failed"))?;
    Ok(Wrapped { nonce: hex::encode(nonce), wrapped: hex::encode(wrapped) })
}

fn unwrap_previous(master: &MasterKey, purpose: &str, w: &Wrapped) -> Option<DbKey> {
    let nonce = hex::decode(&w.nonce).ok().filter(|n| n.len() == 24)?;
    let wrapped = hex::decode(&w.wrapped).ok()?;
    let plain = Zeroizing::new(
        XChaCha20Poly1305::new(master.db_key("previous-keys").bytes().into())
            .decrypt(XNonce::from_slice(&nonce), Payload { msg: &wrapped, aad: &previous_aad(purpose) })
            .ok()?,
    );
    let mut key = Zeroizing::new([0u8; 32]);
    if plain.len() != key.len() {
        return None;
    }
    key.copy_from_slice(&plain);
    Some(DbKey(key))
}

const PLAIN_MARK: &[u8] = b"cedar-vault:v1:may-be-plain:";

fn plain_mark(master: &MasterKey, purpose: &str) -> String {
    hex::encode(hmac(master.0.as_ref(), &[PLAIN_MARK, purpose.as_bytes()]))
}

fn aad(id: &str, kind: &Kind) -> Vec<u8> {
    format!("cedar-vault:v1:{}:{id}", kind.as_str()).into_bytes()
}

fn wrap_key(master: &MasterKey, id: &str, kind: Kind, name: Option<String>, salt: &[u8], kek: &[u8; 32]) -> Result<Slot> {
    let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
    let wrapped = XChaCha20Poly1305::new(kek.into())
        .encrypt(&nonce, Payload { msg: master.0.as_ref(), aad: &aad(id, &kind) })
        .map_err(|_| anyhow!("wrapping the master key failed"))?;
    Ok(Slot { id: id.to_string(), kind, name, created_at: now(), argon2id: None, salt: hex::encode(salt), nonce: hex::encode(nonce), wrapped: hex::encode(wrapped) })
}

/// `None` when the key is wrong (or the slot was tampered with: the tag covers its id and kind).
fn unwrap_key(slot: &Slot, kek: &[u8; 32]) -> Option<MasterKey> {
    let nonce = hex::decode(&slot.nonce).ok().filter(|n| n.len() == 24)?;
    let wrapped = hex::decode(&slot.wrapped).ok()?;
    let plain = Zeroizing::new(
        XChaCha20Poly1305::new(kek.into())
            .decrypt(XNonce::from_slice(&nonce), Payload { msg: &wrapped, aad: &aad(&slot.id, &slot.kind) })
            .ok()?,
    );
    let mut key = Zeroizing::new([0u8; 32]);
    if plain.len() != key.len() {
        return None;
    }
    key.copy_from_slice(&plain);
    Some(MasterKey(key))
}

fn unhex(text: &str) -> Result<Vec<u8>, UnlockError> {
    hex::decode(text).map_err(|_| UnlockError::Other(anyhow!("the key file is damaged")))
}

fn hmac(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC takes a key of any length");
    for part in parts {
        mac.update(part);
    }
    mac.finalize().into_bytes().into()
}

/// 52 base32 letters and digits in groups of four: `ABCD-EFGH-…`.
fn format_recovery(bytes: &[u8; 32]) -> String {
    let text = data_encoding::BASE32_NOPAD.encode(bytes);
    text.as_bytes().chunks(4).map(|c| std::str::from_utf8(c).unwrap_or_default()).collect::<Vec<_>>().join("-")
}

fn parse_recovery(text: &str) -> Option<Zeroizing<[u8; 32]>> {
    let compact: Zeroizing<String> = Zeroizing::new(text.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect());
    let bytes = Zeroizing::new(data_encoding::BASE32_NOPAD.decode(compact.as_bytes()).ok()?);
    let mut out = Zeroizing::new([0u8; 32]);
    if bytes.len() != out.len() {
        return None;
    }
    out.copy_from_slice(&bytes);
    Some(out)
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_vault(dir: &Path) -> (Vault, MasterKey, String) {
        Vault::create(&dir.join("cedar.db.keys"), "correct horse", None, KdfParams::for_tests()).unwrap()
    }

    fn same(a: &MasterKey, b: &MasterKey) -> bool {
        a.0.as_ref() == b.0.as_ref()
    }

    #[test]
    fn the_password_and_the_recovery_key_open_it_and_nothing_else_does() {
        let dir = tempfile::tempdir().unwrap();
        let (vault, master, recovery) = new_vault(dir.path());
        assert!(same(&vault.unlock(&Credential::Password("correct horse".into())).unwrap(), &master));
        assert!(same(&vault.unlock(&Credential::Recovery(recovery.clone())).unwrap(), &master));
        // As a person retypes it: lowercase, spaces for dashes.
        let retyped = recovery.to_lowercase().replace('-', " ");
        assert!(same(&vault.unlock(&Credential::Recovery(retyped)).unwrap(), &master));
        assert!(matches!(vault.unlock(&Credential::Password("correct horsf".into())), Err(UnlockError::Wrong)));
        assert!(matches!(vault.unlock(&Credential::Recovery("AAAA-BBBB".into())), Err(UnlockError::Wrong)));
        assert_eq!(recovery.len(), 52 + 12);
    }

    #[test]
    fn it_reloads_from_disk_and_keeps_nothing_that_opens_it() {
        let dir = tempfile::tempdir().unwrap();
        let (vault, master, recovery) = new_vault(dir.path());
        let text = std::fs::read_to_string(vault.path()).unwrap();
        assert!(!text.contains("correct horse"));
        assert!(!text.contains(&recovery.replace('-', "")));
        assert!(!text.contains(&hex::encode(master.0.as_ref())));
        let loaded = Vault::load(vault.path()).unwrap().unwrap();
        assert!(same(&loaded.unlock(&Credential::Password("correct horse".into())).unwrap(), &master));
        assert!(Vault::load(&dir.path().join("none.keys")).unwrap().is_none());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(vault.path()).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn changing_the_password_keeps_the_master_key() {
        let dir = tempfile::tempdir().unwrap();
        let (mut vault, master, recovery) = new_vault(dir.path());
        vault.set_kdf(KdfParams::for_tests());
        vault.set_password(&master, "battery staple").unwrap();
        assert!(matches!(vault.unlock(&Credential::Password("correct horse".into())), Err(UnlockError::Wrong)));
        let loaded = Vault::load(vault.path()).unwrap().unwrap();
        assert!(same(&loaded.unlock(&Credential::Password("battery staple".into())).unwrap(), &master));
        assert!(same(&loaded.unlock(&Credential::Recovery(recovery)).unwrap(), &master));
        assert!(vault.set_password(&master, "short").is_err());
    }

    #[test]
    fn a_device_unlocks_until_it_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let (mut vault, master, _) = new_vault(dir.path());
        let (id, secret) = vault.add_device(&master, "  Hannes's iPhone\n").unwrap();
        assert_eq!(vault.devices()[0].name, "Hannes's iPhone");
        let cred = || Credential::Device { id: id.clone(), secret: secret.clone() };
        assert!(same(&vault.unlock(&cred()).unwrap(), &master));
        let (other, _) = vault.add_device(&master, "Pixel").unwrap();
        // One device's secret does not open another's slot.
        assert!(matches!(vault.unlock(&Credential::Device { id: other, secret: secret.clone() }), Err(UnlockError::Wrong)));
        assert!(vault.remove_device(&id).unwrap());
        assert!(!vault.remove_device(&id).unwrap());
        assert!(matches!(vault.unlock(&cred()), Err(UnlockError::Wrong)));
        assert_eq!(vault.devices().len(), 1);
    }

    #[test]
    fn a_slot_moved_to_another_id_no_longer_opens() {
        let dir = tempfile::tempdir().unwrap();
        let (mut vault, master, _) = new_vault(dir.path());
        let (id, secret) = vault.add_device(&master, "a").unwrap();
        vault.file.slots.last_mut().unwrap().id = "elsewhere".into();
        assert!(matches!(vault.unlock(&Credential::Device { id: "elsewhere".into(), secret: secret.clone() }), Err(UnlockError::Wrong)));
        assert!(matches!(vault.unlock(&Credential::Device { id, secret }), Err(UnlockError::Wrong)));
    }

    #[test]
    fn two_servers_can_share_one_recovery_key_and_keys_differ_by_purpose() {
        let dir = tempfile::tempdir().unwrap();
        let (_, master, recovery) = new_vault(dir.path());
        let (other, other_master, same_recovery) = Vault::create(&dir.path().join("b.keys"), "another password", Some(&recovery), KdfParams::for_tests()).unwrap();
        assert_eq!(recovery, same_recovery);
        assert!(same(&other.unlock(&Credential::Recovery(recovery)).unwrap(), &other_master));
        assert!(Vault::create(&dir.path().join("b.keys"), "another password", None, KdfParams::for_tests()).is_err());
        assert_ne!(*master.db_key("db:cedar").to_hex(), *master.db_key("db:chat").to_hex());
        let key = master.db_key("db:chat");
        assert_eq!(*DbKey::from_hex(&key.to_hex()).unwrap().to_hex(), *key.to_hex());
    }

    #[test]
    fn a_database_may_be_plain_only_with_a_mark_made_with_the_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.keys");
        let (mut vault, master, _) = Vault::create(&path, "correct horse", None, KdfParams::for_tests()).unwrap();
        assert!(vault.may_be_plain(&master, crate::CEDAR_DB) && vault.may_be_plain(&master, crate::CHAT_DB));
        vault.set_may_be_plain(&master, crate::CEDAR_DB, false).unwrap();
        let mut vault = Vault::load(&path).unwrap().unwrap();
        assert!(!vault.may_be_plain(&master, crate::CEDAR_DB) && vault.may_be_plain(&master, crate::CHAT_DB));
        // Another database's mark, or another key's, does not do.
        let chat = vault.file.may_be_plain[crate::CHAT_DB].clone();
        for forged in [chat, plain_mark(&MasterKey::random(), crate::CEDAR_DB), "00".into(), "no hex".into()] {
            vault.file.may_be_plain.insert(crate::CEDAR_DB.into(), forged);
            assert!(!vault.may_be_plain(&master, crate::CEDAR_DB));
        }
        vault.set_may_be_plain(&master, crate::CEDAR_DB, true).unwrap();
        assert!(Vault::load(&path).unwrap().unwrap().may_be_plain(&master, crate::CEDAR_DB));
    }

    #[test]
    fn a_rotation_ends_what_opened_it_before_and_keeps_the_old_keys_until_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.keys");
        let (mut vault, first, recovery) = Vault::create(&path, "correct horse", None, KdfParams::for_tests()).unwrap();
        let (device, secret) = vault.add_device(&first, "Phone").unwrap();
        vault.set_may_be_plain(&first, crate::CEDAR_DB, false).unwrap();
        assert!(vault.rotate(&first, "short").is_err());

        let (second, new_recovery) = vault.rotate(&first, "battery staple").unwrap();
        let mut vault = Vault::load(&path).unwrap().unwrap();
        vault.set_kdf(KdfParams::for_tests());
        assert_ne!(first.0, second.0);
        for old in [Credential::Password("correct horse".into()), Credential::Recovery(recovery), Credential::Device { id: device, secret }] {
            assert!(matches!(vault.unlock(&old), Err(UnlockError::Wrong)));
        }
        assert!(vault.devices().is_empty());
        for new in [Credential::Password("battery staple".into()), Credential::Recovery(new_recovery)] {
            assert_eq!(vault.unlock(&new).unwrap().0, second.0);
        }
        // Marks are carried over as they were.
        assert!(!vault.may_be_plain(&second, crate::CEDAR_DB) && vault.may_be_plain(&second, crate::CHAT_DB));

        // Again before anything has moved: both earlier keys are there, and only for the new key.
        let (third, _) = vault.rotate(&second, "battery staple").unwrap();
        assert!(vault.previous_keys(&second, crate::CHAT_DB).is_err());
        for purpose in [crate::CEDAR_DB, crate::CHAT_DB, crate::WORKSPACES, crate::CREDENTIALS] {
            let ids = |keys: Vec<DbKey>| keys.iter().map(DbKey::id).collect::<Vec<_>>();
            assert_eq!(ids(vault.previous_keys(&third, purpose).unwrap()), ids(vec![first.db_key(purpose), second.db_key(purpose)]));
            assert_eq!(Vault::load(&path).unwrap().unwrap().file.version, VERSION_ROTATING);
            vault.forget_previous_keys(purpose).unwrap();
            assert!(vault.previous_keys(&third, purpose).unwrap().is_empty());
        }
        assert_eq!(Vault::load(&path).unwrap().unwrap().file.version, VERSION);
    }

    #[test]
    fn only_the_key_proves_that_encryption_is_off() {
        let (key, other) = (MasterKey::random().db_key(crate::CHAT_DB), MasterKey::random().db_key(crate::CHAT_DB));
        assert!(key.is_off_proof(&key.off_proof()));
        for wrong in [other.off_proof(), String::new(), "00".into(), "no hex".into()] {
            assert!(!key.is_off_proof(&wrong));
        }
    }
}
