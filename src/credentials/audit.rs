//! The log of what happened to credentials: every change and every use, and every use that was
//! refused.
//!
//! It is append-only, and made so that tampering shows. Each entry's hash covers the entry and
//! the hash before it, so changing or removing one breaks every hash after it. That alone does
//! not stop somebody who can write the database from rewriting the chain from some entry on, so
//! the head is signed now and then (a *checkpoint*) with a key whose private half is wrapped
//! under the server's key-encryption key: a rewritten chain no longer ends where a checkpoint
//! says it did, and a new checkpoint can't be made without that key. The signatures are
//! ML-DSA-65 with Ed25519 (see [`cedar_vault::pq`]).

use super::Credential;
use crate::store::{now_ms, Store};
use anyhow::Result;
use cedar_vault::pq;
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::Row;
use std::collections::BTreeMap;
use std::sync::Arc;
use uuid::Uuid;

/// The head is signed every this many entries (and whenever somebody asks for a check).
pub const CHECKPOINT_EVERY: i64 = 32;

/// What is about to be written.
pub struct Entry {
    owner: String,
    credential_id: Option<Uuid>,
    credential_name: String,
    event: &'static str,
    run_id: Option<Uuid>,
    detail: Value,
}

impl Entry {
    pub fn new(credential: &Credential, event: &'static str) -> Self {
        Self {
            owner: credential.owner.clone(),
            credential_id: Some(credential.id),
            credential_name: credential.name.clone(),
            event,
            run_id: None,
            detail: json!({}),
        }
    }

    /// Something about the store itself (its keys, an import) rather than one credential.
    pub fn server(name: &str, event: &'static str) -> Self {
        Self { owner: super::SERVER.into(), credential_id: None, credential_name: name.into(), event, run_id: None, detail: json!({}) }
    }

    /// Who did it: an owner, when that is not the credential's (an admin, for the server's).
    pub fn actor(mut self, actor: &str) -> Self {
        self.detail["by"] = json!(actor);
        self
    }

    pub fn owner(mut self, owner: &str) -> Self {
        self.owner = owner.into();
        self
    }

    pub fn run(mut self, run_id: Option<Uuid>) -> Self {
        self.run_id = run_id;
        self
    }

    pub fn detail(mut self, detail: Value) -> Self {
        if let (Some(mine), Some(theirs)) = (self.detail.as_object_mut(), detail.as_object()) {
            for (k, v) in theirs {
                mine.insert(k.clone(), v.clone());
            }
        }
        self
    }
}

/// An entry as it is read back.
#[derive(Debug, Clone, Serialize)]
pub struct Logged {
    pub seq: i64,
    pub at: i64,
    pub credential_id: Option<String>,
    pub credential: String,
    pub event: String,
    pub run_id: Option<String>,
    pub detail: Value,
    /// The entry's hash, in hex.
    pub hash: String,
}

/// What checking the log found.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Verdict {
    /// Every hash is right and every checkpoint is signed by a key of this server.
    pub ok: bool,
    pub entries: i64,
    pub checkpoints: i64,
    /// The last entry a checkpoint covers: entries after it are chained but not signed yet.
    pub signed_through: Option<i64>,
    /// What is wrong, if anything: the first entry whose hash or checkpoint does not hold.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    pub signature: &'static str,
}

#[derive(Clone)]
pub struct Log {
    store: Store,
    /// One writer at a time: each entry needs the hash of the one before it.
    writing: Arc<tokio::sync::Mutex<()>>,
}

/// The hash of an entry whose fields are `body` (see [`entry_body`]), after the entry hashed `prev`.
fn entry_hash(prev: &[u8], body: &Value) -> Vec<u8> {
    let body = body.to_string();
    let mut hasher = Sha256::new();
    hasher.update(b"cedar-credentials-log:v1:");
    hasher.update(prev);
    hasher.update(body.as_bytes());
    hasher.finalize().to_vec()
}

/// What a checkpoint signs: which entry, and its hash.
pub fn checkpoint_message(seq: i64, hash: &[u8]) -> Vec<u8> {
    let mut message = b"cedar-credentials-checkpoint:v1:".to_vec();
    message.extend_from_slice(&seq.to_be_bytes());
    message.extend_from_slice(hash);
    message
}

impl Log {
    pub fn new(store: Store) -> Self {
        Self { store, writing: Arc::default() }
    }

    /// Write `entry`; returns its number.
    pub async fn append(&self, entry: Entry) -> Result<i64> {
        let _one = self.writing.lock().await;
        let prev: Vec<u8> = sqlx::query_scalar("SELECT hash FROM credential_audit ORDER BY seq DESC LIMIT 1")
            .fetch_optional(self.store.pool())
            .await?
            .unwrap_or_else(|| vec![0u8; 32]);
        let at = now_ms();
        let credential_id = entry.credential_id.map(|id| id.to_string());
        let run_id = entry.run_id.map(|id| id.to_string());
        let detail = entry.detail.to_string();
        let hash = entry_hash(&prev, &json!([at, entry.owner, credential_id, entry.credential_name, entry.event, run_id, detail]));
        let done = sqlx::query(
            "INSERT INTO credential_audit (at, owner, credential_id, credential_name, event, run_id, detail, prev_hash, hash) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(at)
        .bind(&entry.owner)
        .bind(credential_id)
        .bind(&entry.credential_name)
        .bind(entry.event)
        .bind(run_id)
        .bind(detail)
        .bind(prev)
        .bind(hash)
        .execute(self.store.pool())
        .await?;
        Ok(done.last_insert_rowid())
    }

    /// `owner`'s entries, newest first: at most `limit`, before entry `before`, and for one
    /// credential if `credential` is given.
    pub async fn list(&self, owner: &str, credential: Option<Uuid>, before: Option<i64>, limit: i64) -> Result<Vec<Logged>> {
        let rows = sqlx::query(
            "SELECT seq, at, credential_id, credential_name, event, run_id, detail, hash FROM credential_audit \
             WHERE owner = ? AND (? IS NULL OR credential_id = ?) AND (? IS NULL OR seq < ?) ORDER BY seq DESC LIMIT ?",
        )
        .bind(owner)
        .bind(credential.map(|c| c.to_string()))
        .bind(credential.map(|c| c.to_string()))
        .bind(before)
        .bind(before)
        .bind(limit.clamp(1, 200))
        .fetch_all(self.store.pool())
        .await?;
        rows.iter()
            .map(|r| {
                Ok(Logged {
                    seq: r.try_get("seq")?,
                    at: r.try_get("at")?,
                    credential_id: r.try_get("credential_id")?,
                    credential: r.try_get("credential_name")?,
                    event: r.try_get("event")?,
                    run_id: r.try_get("run_id")?,
                    detail: serde_json::from_str(r.try_get("detail")?).unwrap_or_else(|_| json!({})),
                    hash: hex::encode(r.try_get::<Vec<u8>, _>("hash")?),
                })
            })
            .collect()
    }

    /// The last entry's number and hash.
    pub async fn head(&self) -> Result<Option<(i64, Vec<u8>)>> {
        let row = sqlx::query("SELECT seq, hash FROM credential_audit ORDER BY seq DESC LIMIT 1").fetch_optional(self.store.pool()).await?;
        row.map(|r| Ok((r.try_get("seq")?, r.try_get("hash")?))).transpose()
    }

    pub async fn has_checkpoint(&self, seq: i64) -> Result<bool> {
        Ok(sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM credential_checkpoints WHERE seq = ?").bind(seq).fetch_one(self.store.pool()).await? > 0)
    }

    pub async fn put_checkpoint(&self, seq: i64, hash: &[u8], key_id: &str, signature: &[u8]) -> Result<()> {
        sqlx::query("INSERT OR IGNORE INTO credential_checkpoints (seq, at, hash, key_id, signature) VALUES (?, ?, ?, ?, ?)")
            .bind(seq)
            .bind(now_ms())
            .bind(hash)
            .bind(key_id)
            .bind(signature)
            .execute(self.store.pool())
            .await?;
        Ok(())
    }

    /// Recompute every hash and check every checkpoint against `keys` (signing keys by id).
    pub async fn verify(&self, keys: &BTreeMap<String, Vec<u8>>) -> Result<Verdict> {
        let rows = sqlx::query("SELECT seq, at, owner, credential_id, credential_name, event, run_id, detail, prev_hash, hash FROM credential_audit ORDER BY seq")
            .fetch_all(self.store.pool())
            .await?;
        let mut verdict = Verdict { ok: true, entries: rows.len() as i64, checkpoints: 0, signed_through: None, problem: None, signature: pq::SIGN_ALG };
        let fail = |verdict: &mut Verdict, problem: String| {
            if verdict.ok {
                verdict.ok = false;
                verdict.problem = Some(problem);
            }
        };
        let mut prev = vec![0u8; 32];
        let mut hashes: BTreeMap<i64, Vec<u8>> = BTreeMap::new();
        let mut expected_seq: Option<i64> = None;
        for r in &rows {
            let seq: i64 = r.try_get("seq")?;
            let stored_prev: Vec<u8> = r.try_get("prev_hash")?;
            let hash: Vec<u8> = r.try_get("hash")?;
            let (at, owner, name, event, detail): (i64, String, String, String, String) =
                (r.try_get("at")?, r.try_get("owner")?, r.try_get("credential_name")?, r.try_get("event")?, r.try_get("detail")?);
            let (credential_id, run_id): (Option<String>, Option<String>) = (r.try_get("credential_id")?, r.try_get("run_id")?);
            let computed = entry_hash(&prev, &json!([at, owner, credential_id, name, event, run_id, detail]));
            if expected_seq.is_some_and(|e| e != seq) {
                fail(&mut verdict, format!("an entry is missing before entry {seq}"));
            }
            if stored_prev != prev || computed != hash {
                fail(&mut verdict, format!("entry {seq} was changed, or an entry before it was changed or removed"));
            }
            expected_seq = Some(seq + 1);
            hashes.insert(seq, hash.clone());
            prev = hash;
        }
        let checkpoints = sqlx::query("SELECT seq, hash, key_id, signature FROM credential_checkpoints ORDER BY seq").fetch_all(self.store.pool()).await?;
        verdict.checkpoints = checkpoints.len() as i64;
        for c in &checkpoints {
            let seq: i64 = c.try_get("seq")?;
            let hash: Vec<u8> = c.try_get("hash")?;
            let key_id: String = c.try_get("key_id")?;
            let signature: Vec<u8> = c.try_get("signature")?;
            if hashes.get(&seq) != Some(&hash) {
                fail(&mut verdict, format!("the log no longer ends at entry {seq} the way its signed checkpoint says: entries were rewritten or removed"));
                continue;
            }
            match keys.get(&key_id) {
                Some(public) if pq::verify(public, &checkpoint_message(seq, &hash), &signature) => verdict.signed_through = Some(seq),
                Some(_) => fail(&mut verdict, format!("the checkpoint at entry {seq} has a wrong signature")),
                None => fail(&mut verdict, format!("the checkpoint at entry {seq} is signed with a key that is not this server's")),
            }
        }
        // Entries exist but every checkpoint is gone: somebody removed them.
        if verdict.entries >= CHECKPOINT_EVERY && verdict.checkpoints == 0 && !keys.is_empty() {
            fail(&mut verdict, "the log has no signed checkpoint, though it is long enough to have some".into());
        }
        Ok(verdict)
    }
}
