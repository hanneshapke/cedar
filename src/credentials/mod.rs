//! The credentials people keep for the agent to use: API keys, logins, cards, bank details.
//!
//! One place for all of them, whoever they belong to: a person's own (theirs alone), the
//! server's (admins manage them, every run may use them), and what cedar keeps for itself (an
//! integration's key, an MCP server's token; see [`crate::secrets::SecretStore`], which is a view
//! of this store).
//!
//! **How they are kept.** Every credential has a random key of its own, which encrypts its
//! fields (XChaCha20-Poly1305) and is wrapped under the server's key-encryption key: derived from
//! the master key when encryption at rest is on, else `CEDAR_SECRET_KEY` (see
//! [`cedar_vault::envelope`]). Logins, cards and bank details are only kept while encryption at
//! rest is on: without it the key that opens them sits in the environment beside the database.
//!
//! **How they are used.** The model never sees a value. It names a credential, and cedar types
//! it into the page it belongs to ([`Use::Type`]), sends it with a request to the host it belongs
//! to ([`Use::Request`]), or hands it to a tool an admin installed ([`Use::Env`]). Where and how
//! is the credential's [`Policy`], and whether the user is asked first. Every use and every
//! change is written to an append-only log whose entries are chained by hash and whose head is
//! signed now and then ([`audit`]).

pub mod api;
pub mod audit;
pub mod broker;
pub mod import;
pub mod totp;

use crate::error::AppError;
use crate::store::{now_ms, Store};
use anyhow::{anyhow, Context, Result};
use cedar_vault::envelope::{ItemKey, Kek, Keyring, Wrapped, ALG};
use cedar_vault::pq::{self, SealKeyPair, SignKeyPair};
use cedar_vault::zeroize::Zeroizing;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sqlx::Row;
use std::collections::BTreeMap;
use std::sync::Arc;
use uuid::Uuid;

/// The owner of the server's credentials.
pub const SERVER: &str = "";
/// The recipient a credential's key is wrapped for on the server.
const KEK_RECIPIENT: &str = "kek";
pub(crate) const MAX_NAME: usize = 64;
pub(crate) const MAX_LABEL: usize = 120;
const MAX_FIELDS: usize = 16;
const MAX_FIELD_NAME: usize = 40;
/// Room for a private key or a certificate.
pub(crate) const MAX_VALUE: usize = 16 * 1024;
const MAX_META: usize = 16;
pub(crate) const MAX_META_VALUE: usize = 500;
const MAX_HOSTS: usize = 16;
/// How many credentials one owner may keep.
pub const MAX_PER_OWNER: i64 = 500;
/// What a client says a sealed secret is for (HPKE's `info`).
pub const SEAL_INFO: &[u8] = b"cedar-credentials:v1:seal";

/// What a credential is. It decides what is asked for it, and whether it is kept at all without
/// encryption at rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    ApiKey,
    Login,
    Card,
    Bank,
    Note,
    /// What cedar keeps for itself. Never offered to the model.
    System,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::ApiKey => "api_key",
            Kind::Login => "login",
            Kind::Card => "card",
            Kind::Bank => "bank",
            Kind::Note => "note",
            Kind::System => "system",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Kind::ApiKey, Kind::Login, Kind::Card, Kind::Bank, Kind::Note, Kind::System].into_iter().find(|k| k.as_str() == s)
    }

    /// Kept only while encryption at rest is on.
    pub fn sensitive(self) -> bool {
        matches!(self, Kind::Login | Kind::Card | Kind::Bank)
    }

    pub fn default_approval(self) -> Approval {
        if self.sensitive() { Approval::Always } else { Approval::First }
    }

    pub fn default_uses(self) -> Vec<Use> {
        match self {
            Kind::ApiKey => vec![Use::Request],
            Kind::Login | Kind::Card | Kind::Bank | Kind::Note => vec![Use::Type],
            Kind::System => vec![],
        }
    }
}

/// A way a credential reaches where it is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Use {
    /// Typed into a page of one of its hosts, by the browser or the computer.
    Type,
    /// Sent with an HTTP request to one of its hosts, by cedar, for the model or for code in the
    /// sandbox that asks the broker.
    Request,
    /// Handed to a personal tool as an environment variable. The tool's code then has the value.
    Env,
}

impl Use {
    pub fn as_str(self) -> &'static str {
        match self {
            Use::Type => "type",
            Use::Request => "request",
            Use::Env => "env",
        }
    }
}

/// Whether the user is asked before a credential is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Approval {
    Never,
    /// Asked until they answer "always" for that tool.
    First,
    /// Asked every time; a run nobody answers can't use it.
    Always,
}

/// Where a request carries the credential.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Inject {
    /// A header, with what goes before the value (`"Bearer "`).
    Header { name: String, #[serde(default)] prefix: String },
    /// A query parameter.
    Query { name: String },
    /// HTTP Basic, with the username from the credential's `username`.
    Basic,
}

impl Default for Inject {
    fn default() -> Self {
        Inject::Header { name: "Authorization".into(), prefix: "Bearer ".into() }
    }
}

/// Where and how a credential may be used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Policy {
    /// The hosts it belongs to: it is typed and sent there (and on hosts below them) and nowhere
    /// else, whatever a page or the model says.
    #[serde(default)]
    pub hosts: Vec<String>,
    pub uses: Vec<Use>,
    pub approval: Approval,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inject: Option<Inject>,
    /// The only tools that may use it; `None` for any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<String>>,
}

/// A policy as a client sends it: what it leaves out follows from the kind.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyInput {
    pub hosts: Option<Vec<String>>,
    pub uses: Option<Vec<Use>>,
    pub approval: Option<Approval>,
    pub inject: Option<Inject>,
    pub tools: Option<Vec<String>>,
}

/// A credential, without its values.
#[derive(Debug, Clone, Serialize)]
pub struct Credential {
    pub id: Uuid,
    #[serde(skip)]
    pub owner: String,
    /// `mine`, or `server` for one every run may use.
    pub scope: &'static str,
    /// Set for what cedar keeps for itself: the name it knows it by.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    pub kind: Kind,
    pub name: String,
    pub label: String,
    /// What people and the model may read about it: a username, an address.
    #[serde(rename = "about")]
    pub meta: Map<String, Value>,
    pub policy: Policy,
    /// The names of the fields that hold a value.
    pub fields: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub last_used_at: Option<i64>,
    pub expires_at: Option<i64>,
}

impl Credential {
    pub fn expired(&self) -> bool {
        self.expires_at.is_some_and(|at| at <= now_ms())
    }

    /// What the model is told about it: everything but the values.
    pub fn for_model(&self) -> Value {
        json!({
            "name": self.name, "kind": self.kind, "label": self.label, "about": self.meta,
            "fields": self.fields, "hosts": self.policy.hosts,
            "use": self.policy.uses, "asks_first": self.policy.approval != Approval::Never,
        })
    }
}

/// What a client sends to make a credential.
pub struct NewCredential {
    pub owner: String,
    pub kind: Kind,
    pub name: String,
    pub label: String,
    pub meta: Map<String, Value>,
    pub fields: BTreeMap<String, Zeroizing<String>>,
    pub policy: PolicyInput,
    pub expires_at: Option<i64>,
}

/// What a client sends to change one. `None` leaves a part as it is.
#[derive(Default)]
pub struct Change {
    pub label: Option<String>,
    pub meta: Option<Map<String, Value>>,
    /// Fields to set; an empty value removes the field.
    pub fields: BTreeMap<String, Zeroizing<String>>,
    pub policy: Option<PolicyInput>,
    /// `Some(None)` removes the date.
    pub expires_at: Option<Option<i64>>,
}

/// Who is using a credential, and where.
pub struct UseRequest<'a> {
    pub how: Use,
    pub tool: &'a str,
    /// The page the value is typed on, or the address a request goes to.
    pub url: Option<&'a str>,
    pub run_id: Option<Uuid>,
}

/// A credential's value on its way to where it is used.
pub struct Used {
    pub credential: Credential,
    pub field: String,
    pub value: Zeroizing<String>,
}

/// What the user is asked before a credential is used (see [`Credentials::question`]).
pub struct Question {
    pub reason: String,
    /// What "always allow" would cover, as shown; `None` when it is asked every time.
    pub always: Option<String>,
    /// What an "always" is remembered as.
    pub grant: String,
}

/// The approval rule "always" answers for credentials are remembered under.
pub const GRANT_RULE: &str = "credentials";

fn grant(credential: &Credential, tool: &str) -> String {
    format!("{}:{tool}", credential.id)
}

/// Why a credential was not used, in words the model can act on. Never holds a value.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Refused(pub String);

impl From<anyhow::Error> for Refused {
    fn from(e: anyhow::Error) -> Self {
        tracing::warn!(error = %format!("{e:#}"), "a saved credential could not be read");
        Refused("the saved credential can't be read on this server; tell the user".into())
    }
}

impl From<sqlx::Error> for Refused {
    fn from(e: sqlx::Error) -> Self {
        anyhow::Error::from(e).into()
    }
}

/// The store of credentials.
#[derive(Clone)]
pub struct Credentials {
    store: Store,
    keys: Option<Arc<Keyring>>,
    /// Encryption at rest is on.
    encrypted: bool,
    audit: audit::Log,
    /// Hosts tests stand in for: reached over http, at an address of their choosing.
    test_hosts: Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
}

impl Credentials {
    pub fn new(store: Store, keys: Option<Keyring>, encrypted: bool) -> Self {
        Self { audit: audit::Log::new(store.clone()), store, keys: keys.map(Arc::new), encrypted, test_hosts: Arc::default() }
    }

    /// Whether anything can be kept here: there is a key to encrypt it under.
    pub fn available(&self) -> bool {
        self.keys.is_some()
    }

    /// Whether logins, cards and bank details can be kept: encryption at rest is on.
    pub fn encrypted(&self) -> bool {
        self.encrypted
    }

    /// For tests: `host` is a stand-in on this machine, reached over http.
    #[doc(hidden)]
    pub fn trust_for_tests(&self, host: &str) {
        self.test_hosts.lock().unwrap().insert(host.to_string());
    }

    pub(crate) fn resolves_for_tests(&self, host: &str) -> bool {
        self.test_hosts.lock().unwrap().contains(host)
    }

    /// Whether `url` is on `host` (or below it), over https.
    fn on(&self, url: &str, host: &str) -> bool {
        on_host(url, host) || (self.resolves_for_tests(host) && host_of(url).as_deref() == Some(host))
    }

    pub(crate) fn store(&self) -> &Store {
        &self.store
    }

    pub fn audit(&self) -> &audit::Log {
        &self.audit
    }

    fn keys(&self) -> Result<&Keyring, AppError> {
        self.keys.as_deref().ok_or_else(|| {
            AppError::Conflict(
                "credentials can't be kept on this server yet: turn encryption on (Settings → Encryption), or set CEDAR_SECRET_KEY".into(),
            )
        })
    }

    fn keyring(&self) -> Result<&Keyring> {
        self.keys.as_deref().ok_or_else(|| anyhow!("no key to open saved credentials with (no CEDAR_SECRET_KEY, and encryption is off)"))
    }

    // -- people's credentials ---------------------------------------------------------------

    /// Save a new credential. `actor` is who asked, for the log.
    pub async fn create(&self, actor: &str, new: NewCredential) -> Result<Credential, AppError> {
        let keys = self.keys()?;
        if new.kind == Kind::System {
            return Err(AppError::BadRequest("kind is one of api_key, login, card, bank, note".into()));
        }
        self.check_kind(new.kind)?;
        let name = check_name(&new.name)?;
        let label = check_label(&new.label)?;
        let meta = check_meta(new.meta)?;
        let policy = check_policy(new.kind, None, new.policy)?;
        if new.fields.is_empty() {
            return Err(AppError::BadRequest("a credential needs at least one field with a value".into()));
        }
        for (field, value) in &new.fields {
            check_field(field, value)?;
        }
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM credentials WHERE owner = ? AND slot IS NULL")
            .bind(&new.owner)
            .fetch_one(self.store.pool())
            .await?;
        if count >= MAX_PER_OWNER {
            return Err(AppError::Conflict(format!("no more than {MAX_PER_OWNER} credentials can be kept; remove one first")));
        }
        let id = Uuid::now_v7();
        let now = now_ms();
        let item = ItemKey::random();
        let wrapped = keys.wrap(&key_aad(id), item.bytes())?;
        let mut tx = self.store.pool().begin().await?;
        let inserted = sqlx::query(
            "INSERT INTO credentials (id, owner, slot, kind, name, label, meta, policy, created_at, updated_at, expires_at) \
             VALUES (?, ?, NULL, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id.to_string())
        .bind(&new.owner)
        .bind(new.kind.as_str())
        .bind(&name)
        .bind(&label)
        .bind(Value::Object(meta).to_string())
        .bind(serde_json::to_string(&policy).map_err(anyhow::Error::from)?)
        .bind(now)
        .bind(now)
        .bind(new.expires_at)
        .execute(&mut *tx)
        .await;
        match inserted {
            Err(sqlx::Error::Database(e)) if e.is_unique_violation() => {
                return Err(AppError::Conflict(format!("there is already a credential named {name:?}")));
            }
            other => other?,
        };
        insert_key(&mut tx, id, &wrapped).await?;
        for (field, value) in &new.fields {
            put_field(&mut tx, id, &item, field, value.as_bytes(), now).await?;
        }
        tx.commit().await?;
        let saved = self.load(id).await?.ok_or_else(|| anyhow!("the credential just saved is gone"))?;
        self.log(audit::Entry::new(&saved, "created").actor(actor).detail(json!({ "fields": saved.fields }))).await?;
        Ok(saved)
    }

    /// Change a credential. Its kind and its name stay.
    pub async fn update(&self, actor: &str, current: &Credential, change: Change) -> Result<Credential, AppError> {
        let keys = self.keys()?;
        if current.slot.is_some() {
            return Err(AppError::Conflict("this one is kept by Cedar for an integration; change it where the integration is set up".into()));
        }
        self.check_kind(current.kind)?;
        let id = current.id;
        let now = now_ms();
        let label = change.label.as_deref().map(check_label).transpose()?;
        let meta = change.meta.map(check_meta).transpose()?;
        let policy = change.policy.map(|p| check_policy(current.kind, Some(&current.policy), p)).transpose()?;
        for (field, value) in &change.fields {
            if !value.is_empty() {
                check_field(field, value)?;
            }
        }
        let mut changed: Vec<&str> = Vec::new();
        // Read before the transaction begins, which holds a memory database's one connection.
        let item = if change.fields.is_empty() { None } else { Some(self.item_key(keys, id).await?) };
        let mut tx = self.store.pool().begin().await?;
        if let Some(label) = &label {
            sqlx::query("UPDATE credentials SET label = ? WHERE id = ?").bind(label).bind(id.to_string()).execute(&mut *tx).await?;
            changed.push("label");
        }
        if let Some(meta) = meta {
            sqlx::query("UPDATE credentials SET meta = ? WHERE id = ?").bind(Value::Object(meta).to_string()).bind(id.to_string()).execute(&mut *tx).await?;
            changed.push("about");
        }
        if let Some(policy) = &policy {
            sqlx::query("UPDATE credentials SET policy = ? WHERE id = ?")
                .bind(serde_json::to_string(policy).map_err(anyhow::Error::from)?)
                .bind(id.to_string())
                .execute(&mut *tx)
                .await?;
            changed.push("policy");
        }
        if let Some(expires_at) = change.expires_at {
            sqlx::query("UPDATE credentials SET expires_at = ? WHERE id = ?").bind(expires_at).bind(id.to_string()).execute(&mut *tx).await?;
            changed.push("expires_at");
        }
        let mut fields: Vec<String> = Vec::new();
        if let Some(item) = &item {
            for (field, value) in &change.fields {
                if value.is_empty() {
                    sqlx::query("DELETE FROM credential_fields WHERE credential_id = ? AND field = ?").bind(id.to_string()).bind(field).execute(&mut *tx).await?;
                } else {
                    put_field(&mut tx, id, item, field, value.as_bytes(), now).await?;
                }
                fields.push(field.clone());
            }
            let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM credential_fields WHERE credential_id = ?").bind(id.to_string()).fetch_one(&mut *tx).await?;
            if left == 0 {
                return Err(AppError::BadRequest("a credential needs at least one field with a value; delete it instead".into()));
            }
            if left as usize > MAX_FIELDS {
                return Err(AppError::BadRequest(format!("a credential has at most {MAX_FIELDS} fields")));
            }
        }
        sqlx::query("UPDATE credentials SET updated_at = ? WHERE id = ?").bind(now).bind(id.to_string()).execute(&mut *tx).await?;
        tx.commit().await?;
        // A changed value or policy is not what "always" was answered for.
        if !fields.is_empty() || policy.is_some() {
            self.forget_grants(current).await?;
        }
        let saved = self.load(id).await?.ok_or(AppError::NotFound("no such credential"))?;
        self.log(audit::Entry::new(&saved, "updated").actor(actor).detail(json!({ "changed": changed, "fields": fields }))).await?;
        Ok(saved)
    }

    pub async fn delete(&self, actor: &str, current: &Credential) -> Result<(), AppError> {
        if current.slot.is_some() {
            return Err(AppError::Conflict("this one is kept by Cedar for an integration; remove it where the integration is set up".into()));
        }
        self.forget_grants(current).await?;
        sqlx::query("DELETE FROM credentials WHERE id = ?").bind(current.id.to_string()).execute(self.store.pool()).await?;
        self.log(audit::Entry::new(current, "deleted").actor(actor)).await?;
        Ok(())
    }

    /// The "always" answers given for this credential stop counting.
    pub async fn forget_grants(&self, credential: &Credential) -> Result<()> {
        sqlx::query("DELETE FROM approval_grants WHERE rule = 'credentials' AND scope LIKE ?")
            .bind(format!("{}:%", credential.id))
            .execute(self.store.pool())
            .await?;
        Ok(())
    }

    /// `owner`'s credentials, then (with `server`) the server's; with `system`, what cedar keeps
    /// for itself too. Sorted by name.
    pub async fn list(&self, owner: &str, server: bool, system: bool) -> Result<Vec<Credential>> {
        let rows = sqlx::query(&format!("{SELECT} WHERE (owner = ? OR (? AND owner = '')) AND (? OR slot IS NULL) ORDER BY owner = '', name"))
            .bind(owner)
            .bind(server)
            .bind(system)
            .fetch_all(self.store.pool())
            .await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(self.read_row(&row).await?);
        }
        Ok(out)
    }

    async fn load(&self, id: Uuid) -> Result<Option<Credential>> {
        let row = sqlx::query(&format!("{SELECT} WHERE id = ?")).bind(id.to_string()).fetch_optional(self.store.pool()).await?;
        match row {
            Some(row) => {
                Ok(Some(self.read_row(&row).await?))
            }
            None => Ok(None),
        }
    }

    /// The credential `id` if `owner` may see it: their own, or the server's.
    pub async fn get(&self, owner: &str, id: Uuid) -> Result<Option<Credential>> {
        Ok(self.load(id).await?.filter(|c| c.owner == owner || c.owner == SERVER).map(|mut c| {
            c.scope = scope_for(&c.owner);
            c
        }))
    }

    /// The credential a run of `owner` means by `name`: their own first, then the server's.
    pub async fn find(&self, owner: &str, name: &str) -> Result<Option<Credential>> {
        let row = sqlx::query(&format!("{SELECT} WHERE name = ? AND slot IS NULL AND (owner = ? OR owner = '') ORDER BY owner = '' LIMIT 1"))
            .bind(name)
            .bind(owner)
            .fetch_optional(self.store.pool())
            .await?;
        match row {
            Some(row) => Ok(Some(self.read_row(&row).await?)),
            None => Ok(None),
        }
    }

    async fn read_row(&self, row: &sqlx::sqlite::SqliteRow) -> Result<Credential> {
        let id: String = row.try_get("id")?;
        let kind: String = row.try_get("kind")?;
        let kind = Kind::parse(&kind).ok_or_else(|| anyhow!("unknown credential kind {kind:?}"))?;
        let owner: String = row.try_get("owner")?;
        let fields: Vec<String> = sqlx::query_scalar("SELECT field FROM credential_fields WHERE credential_id = ? ORDER BY field")
            .bind(&id)
            .fetch_all(self.store.pool())
            .await?;
        let policy: String = row.try_get("policy")?;
        let policy = serde_json::from_str(&policy).unwrap_or_else(|_| Policy { hosts: vec![], uses: vec![], approval: kind.default_approval(), inject: None, tools: None });
        Ok(Credential {
            id: Uuid::parse_str(&id)?,
            scope: scope_for(&owner),
            owner,
            slot: row.try_get("slot")?,
            kind,
            name: row.try_get("name")?,
            label: row.try_get("label")?,
            meta: serde_json::from_str::<Value>(row.try_get("meta")?).ok().and_then(|v| v.as_object().cloned()).unwrap_or_default(),
            policy,
            fields,
            created_at: row.try_get("created_at")?,
            updated_at: row.try_get("updated_at")?,
            last_used_at: row.try_get("last_used_at")?,
            expires_at: row.try_get("expires_at")?,
        })
    }

    async fn item_key(&self, keys: &Keyring, id: Uuid) -> Result<ItemKey> {
        let row = sqlx::query("SELECT key_id, nonce, wrapped FROM credential_keys WHERE credential_id = ? AND recipient = ?")
            .bind(id.to_string())
            .bind(KEK_RECIPIENT)
            .fetch_optional(self.store.pool())
            .await?
            .ok_or_else(|| anyhow!("the credential has no key"))?;
        let wrapped = Wrapped { key_id: row.try_get("key_id")?, nonce: row.try_get("nonce")?, ciphertext: row.try_get("wrapped")? };
        ItemKey::from_bytes(&keys.unwrap(&key_aad(id), &wrapped)?)
    }

    /// One field's value, decrypted. For cedar's own use and for [`Self::reveal`]; what a run
    /// asks for goes through [`Self::use_field`].
    async fn value(&self, id: Uuid, field: &str) -> Result<Option<Zeroizing<String>>> {
        let keys = self.keyring()?;
        let Some(row) = sqlx::query("SELECT nonce, ciphertext FROM credential_fields WHERE credential_id = ? AND field = ?")
            .bind(id.to_string())
            .bind(field)
            .fetch_optional(self.store.pool())
            .await?
        else {
            return Ok(None);
        };
        let item = self.item_key(keys, id).await?;
        let nonce: Vec<u8> = row.try_get("nonce")?;
        let ciphertext: Vec<u8> = row.try_get("ciphertext")?;
        let plain = item.open(&field_aad(id, field), &nonce, &ciphertext)?;
        Ok(Some(Zeroizing::new(String::from_utf8(plain.to_vec()).context("a saved value is not text")?)))
    }

    /// Every value of a credential, for its owner to read. The caller has checked who asks.
    pub async fn reveal(&self, actor: &str, credential: &Credential) -> Result<BTreeMap<String, Zeroizing<String>>, AppError> {
        self.keys()?;
        let mut out = BTreeMap::new();
        for field in &credential.fields {
            if let Some(value) = self.value(credential.id, field).await? {
                out.insert(field.clone(), value);
            }
        }
        self.log(audit::Entry::new(credential, "revealed").actor(actor)).await?;
        Ok(out)
    }

    // -- use by runs ------------------------------------------------------------------------

    /// The credential and field `reference` names (`name`, or `name/field`), for `owner`.
    pub async fn resolve(&self, owner: &str, reference: &str, how: Use) -> Result<(Credential, String), Refused> {
        let (name, field) = match reference.trim().split_once('/') {
            Some((n, f)) => (n.trim(), Some(f.trim())),
            None => (reference.trim(), None),
        };
        let credential = self
            .find(owner, name)
            .await?
            .ok_or_else(|| Refused(format!("there is no saved credential named {name:?}; see saved_credentials")))?;
        let field = match field {
            Some(f) if credential.fields.iter().any(|x| x == f) => f.to_string(),
            Some(f) => {
                return Err(Refused(format!("the credential {:?} has no field {f:?}: it keeps {}", credential.name, credential.fields.join(", "))));
            }
            None if credential.fields.len() == 1 => credential.fields[0].clone(),
            None if how == Use::Request && credential.fields.iter().any(|f| f == "value") => "value".into(),
            None => {
                return Err(Refused(format!("name the field as \"{}/<field>\": it keeps {}", credential.name, credential.fields.join(", "))));
            }
        };
        Ok((credential, field))
    }

    /// Whether `request` is within what `credential`'s policy allows, apart from asking the user.
    pub fn permits(&self, credential: &Credential, request: &UseRequest<'_>) -> Result<(), Refused> {
        let name = &credential.name;
        if credential.expired() {
            return Err(Refused(format!("the saved credential {name:?} has expired; ask the user to renew it")));
        }
        if credential.kind.sensitive() && !self.encrypted {
            return Err(Refused(format!("the saved credential {name:?} is not used while encryption is turned off on this server; tell the user")));
        }
        if !credential.policy.uses.contains(&request.how) {
            let way = match request.how {
                Use::Type => "typed into a page",
                Use::Request => "sent with a request",
                Use::Env => "handed to a tool",
            };
            return Err(Refused(format!("the saved credential {name:?} may not be {way}; its owner can allow that in Settings → Credentials")));
        }
        if let Some(tools) = &credential.policy.tools {
            if !tools.iter().any(|t| t == request.tool) {
                return Err(Refused(format!("the saved credential {name:?} is not for the tool {}", request.tool)));
            }
        }
        if matches!(request.how, Use::Type | Use::Request) {
            let hosts = &credential.policy.hosts;
            let on = request.url.is_some_and(|url| hosts.iter().any(|h| self.on(url, h)));
            if !on {
                let place = if request.how == Use::Type { "typed on" } else { "sent to" };
                return Err(Refused(format!(
                    "the saved credential {name:?} is only {place} {} (over https), and this is another place{}",
                    if hosts.is_empty() { "the hosts its owner names, and it names none yet".to_string() } else { hosts.join(", ") },
                    if request.how == Use::Type { "; navigate there first" } else { "" },
                )));
            }
        }
        Ok(())
    }

    /// The value of the field `reference` names, if `request` is within its policy. The caller
    /// has asked the user where the policy says to (see [`Self::gate`]). Written to the log
    /// either way.
    pub async fn use_field(&self, owner: &str, reference: &str, request: UseRequest<'_>) -> Result<Used, Refused> {
        let (credential, field) = self.resolve(owner, reference, request.how).await?;
        let host = request.url.and_then(host_of);
        let detail = json!({ "how": request.how.as_str(), "tool": request.tool, "field": field, "host": host });
        if let Err(refused) = self.permits(&credential, &request) {
            let mut detail = detail;
            detail["why"] = json!(refused.0);
            self.log(audit::Entry::new(&credential, "refused").actor(owner).run(request.run_id).detail(detail)).await?;
            return Err(refused);
        }
        let stored = self
            .value(credential.id, &field)
            .await?
            .ok_or_else(|| Refused(format!("the saved {field} of {:?} is gone; the user has to store it again", credential.name)))?;
        // A one-time code is worked out here, so the seed never leaves.
        let value = if field == totp::FIELD {
            Zeroizing::new(totp::now(&stored).map_err(|e| Refused(format!("the saved one-time code of {:?} can't be worked out: {e}", credential.name)))?)
        } else {
            stored
        };
        sqlx::query("UPDATE credentials SET last_used_at = ? WHERE id = ?").bind(now_ms()).bind(credential.id.to_string()).execute(self.store.pool()).await?;
        self.log(audit::Entry::new(&credential, "used").actor(owner).run(request.run_id).detail(detail)).await?;
        Ok(Used { credential, field, value })
    }

    /// Whether `tool` may use `credential` without the user being asked now: its policy asks
    /// never, or asks until "always" and that was answered for this tool.
    pub async fn standing(&self, owner: &str, credential: &Credential, tool: &str) -> Result<bool> {
        match credential.policy.approval {
            Approval::Never => Ok(true),
            Approval::Always => Ok(false),
            Approval::First => self.store.granted(owner, GRANT_RULE, &[grant(credential, tool)]).await,
        }
    }

    /// What the user is asked before `tool` uses the credential `reference` names, if its
    /// policy says to ask: what the card says, and what "always" would be remembered as (`None`
    /// for a credential that asks every time). `Ok(None)`: nothing to ask, or nothing to find,
    /// which the tool then says in its own words.
    pub async fn question(&self, owner: &str, reference: &str, how: Use, tool: &str, place: Option<&str>) -> Result<Option<Question>> {
        let Ok((credential, field)) = self.resolve(owner, reference, how).await else { return Ok(None) };
        if credential.policy.approval == Approval::Never {
            return Ok(None);
        }
        let what = match credential.kind {
            Kind::ApiKey => "API key",
            Kind::Login => "login",
            Kind::Card => "card",
            Kind::Bank => "bank details",
            Kind::Note | Kind::System => "secret",
        };
        let at = place.and_then(host_of).or_else(|| credential.policy.hosts.first().cloned()).unwrap_or_else(|| "its site".into());
        let title = if credential.label.is_empty() { credential.name.clone() } else { credential.label.clone() };
        let reason = match how {
            Use::Type => format!("Type the {field} of your saved {what} “{title}” on {at}"),
            Use::Request => format!("Send a request to {at} with your saved {what} “{title}”"),
            Use::Env => format!("Hand your saved {what} “{title}” to the tool {tool}"),
        };
        let always = (credential.policy.approval == Approval::First).then(|| format!("“{title}” with {tool}"));
        Ok(Some(Question { reason, always, grant: grant(&credential, tool) }))
    }

    /// What `owner`'s runs may use, for the prompt's note and `saved_credentials`.
    pub async fn for_runs(&self, owner: &str) -> Result<Vec<Credential>> {
        if !self.available() {
            return Ok(Vec::new());
        }
        Ok(self.list(owner, true, false).await?.into_iter().filter(|c| !c.policy.uses.is_empty() && !c.expired()).collect())
    }

    // -- what cedar keeps for itself --------------------------------------------------------

    /// Save `value` as the secret cedar knows as `slot`, with `meta` (shown to admins).
    pub async fn put_slot(&self, slot: &str, value: &str, meta: &Value) -> Result<()> {
        let keys = self.keyring()?;
        let now = now_ms();
        let existing: Option<String> = sqlx::query_scalar("SELECT id FROM credentials WHERE slot = ?").bind(slot).fetch_optional(self.store.pool()).await?;
        // Read before the transaction begins: a database in memory has one connection, which
        // the transaction then holds.
        let existing = match existing {
            Some(id) => {
                let id = Uuid::parse_str(&id)?;
                Some((id, self.item_key(keys, id).await))
            }
            None => None,
        };
        let mut tx = self.store.pool().begin().await?;
        let (id, item) = match existing {
            // A key that no longer opens (another CEDAR_SECRET_KEY) is replaced with the value.
            Some((id, opened)) => {
                let item = match opened {
                    Ok(item) => item,
                    Err(_) => {
                        let item = ItemKey::random();
                        sqlx::query("DELETE FROM credential_keys WHERE credential_id = ?").bind(id.to_string()).execute(&mut *tx).await?;
                        insert_key(&mut tx, id, &keys.wrap(&key_aad(id), item.bytes())?).await?;
                        item
                    }
                };
                sqlx::query("UPDATE credentials SET meta = ?, updated_at = ? WHERE id = ?").bind(meta.to_string()).bind(now).bind(id.to_string()).execute(&mut *tx).await?;
                (id, item)
            }
            None => {
                let id = Uuid::now_v7();
                let item = ItemKey::random();
                sqlx::query(
                    "INSERT INTO credentials (id, owner, slot, kind, name, meta, policy, created_at, updated_at) VALUES (?, '', ?, 'system', ?, ?, '{}', ?, ?)",
                )
                .bind(id.to_string())
                .bind(slot)
                .bind(slot)
                .bind(meta.to_string())
                .bind(now)
                .bind(now)
                .execute(&mut *tx)
                .await?;
                insert_key(&mut tx, id, &keys.wrap(&key_aad(id), item.bytes())?).await?;
                (id, item)
            }
        };
        put_field(&mut tx, id, &item, SLOT_FIELD, value.as_bytes(), now).await?;
        tx.commit().await?;
        Ok(())
    }

    /// The value cedar keeps as `slot`, or `None` if nothing is saved there.
    pub async fn get_slot(&self, slot: &str) -> Result<Option<Zeroizing<String>>> {
        let Some(id) = sqlx::query_scalar::<_, String>("SELECT id FROM credentials WHERE slot = ?").bind(slot).fetch_optional(self.store.pool()).await? else {
            return Ok(None);
        };
        self.value(Uuid::parse_str(&id)?, SLOT_FIELD).await
    }

    pub async fn slot_meta(&self, slot: &str) -> Result<Option<Value>> {
        let meta: Option<String> = sqlx::query_scalar("SELECT meta FROM credentials WHERE slot = ?").bind(slot).fetch_optional(self.store.pool()).await?;
        meta.map(|m| Ok(serde_json::from_str(&m)?)).transpose()
    }

    /// The slots that start with `prefix`, sorted.
    pub async fn slots_with_prefix(&self, prefix: &str) -> Result<Vec<String>> {
        let slots: Vec<String> = sqlx::query_scalar("SELECT slot FROM credentials WHERE slot IS NOT NULL ORDER BY slot").fetch_all(self.store.pool()).await?;
        Ok(slots.into_iter().filter(|s| s.starts_with(prefix)).collect())
    }

    // -- keys -------------------------------------------------------------------------------

    /// Move what the `secrets` table of earlier versions holds into this store. `legacy` is the
    /// key those rows were encrypted under (`CEDAR_SECRET_KEY`); a row it does not open stays
    /// where it is. Returns how many moved.
    pub async fn adopt_legacy(&self, legacy: Option<&[u8; 32]>) -> Result<usize> {
        use chacha20poly1305::aead::{Aead, KeyInit, Payload};
        use chacha20poly1305::{XChaCha20Poly1305, XNonce};
        let (Some(legacy), true) = (legacy, self.available()) else { return Ok(0) };
        let cipher = XChaCha20Poly1305::new(legacy.into());
        let rows = sqlx::query("SELECT name, nonce, ciphertext, meta FROM secrets").fetch_all(self.store.pool()).await?;
        let mut moved = 0;
        for row in rows {
            let name: String = row.try_get("name")?;
            let nonce: Vec<u8> = row.try_get("nonce")?;
            let ciphertext: Vec<u8> = row.try_get("ciphertext")?;
            let meta: String = row.try_get("meta")?;
            if nonce.len() != 24 {
                continue;
            }
            let Ok(plain) = cipher.decrypt(XNonce::from_slice(&nonce), Payload { msg: &ciphertext, aad: name.as_bytes() }) else {
                tracing::warn!(name = %name, "a saved secret from an earlier version does not open with CEDAR_SECRET_KEY; left where it is");
                continue;
            };
            let plain = Zeroizing::new(plain);
            let Ok(text) = std::str::from_utf8(&plain) else { continue };
            // What was saved here since (the setting made again) wins over the old row.
            if sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM credentials WHERE slot = ?").bind(&name).fetch_one(self.store.pool()).await? == 0 {
                self.put_slot(&name, text, &serde_json::from_str(&meta).unwrap_or_else(|_| json!({}))).await?;
            }
            sqlx::query("DELETE FROM secrets WHERE name = ?").bind(&name).execute(self.store.pool()).await?;
            moved += 1;
        }
        Ok(moved)
    }

    /// Wrap under the current key every credential's key (and key pair) that is under another
    /// one this server still has: after the master key was rotated, or encryption turned on.
    /// Returns how many moved, and how many are left under a key that is not here.
    pub async fn rewrap(&self) -> Result<(usize, usize)> {
        let Some(keys) = self.keys.as_deref() else { return Ok((0, 0)) };
        self.rewrap_to(keys, keys.primary()).await
    }

    async fn rewrap_to(&self, keys: &Keyring, to: &Kek) -> Result<(usize, usize)> {
        let (mut moved, mut left) = (0, 0);
        let rows = sqlx::query("SELECT credential_id, key_id, nonce, wrapped FROM credential_keys WHERE recipient = ? AND key_id != ?")
            .bind(KEK_RECIPIENT)
            .bind(to.id())
            .fetch_all(self.store.pool())
            .await?;
        for row in rows {
            let id: String = row.try_get("credential_id")?;
            let aad = key_aad(Uuid::parse_str(&id)?);
            let wrapped = Wrapped { key_id: row.try_get("key_id")?, nonce: row.try_get("nonce")?, ciphertext: row.try_get("wrapped")? };
            let Ok(key) = keys.unwrap(&aad, &wrapped) else {
                left += 1;
                continue;
            };
            let again = to.wrap(&aad, &key)?;
            sqlx::query("UPDATE credential_keys SET key_id = ?, nonce = ?, wrapped = ? WHERE credential_id = ? AND recipient = ?")
                .bind(&again.key_id)
                .bind(&again.nonce)
                .bind(&again.ciphertext)
                .bind(&id)
                .bind(KEK_RECIPIENT)
                .execute(self.store.pool())
                .await?;
            moved += 1;
        }
        let rows = sqlx::query("SELECT id, kek_id, nonce, wrapped FROM credential_keypairs WHERE kek_id != ?").bind(to.id()).fetch_all(self.store.pool()).await?;
        for row in rows {
            let id: String = row.try_get("id")?;
            let wrapped = Wrapped { key_id: row.try_get("kek_id")?, nonce: row.try_get("nonce")?, ciphertext: row.try_get("wrapped")? };
            let Ok(private) = keys.unwrap(&keypair_aad(&id), &wrapped) else {
                left += 1;
                continue;
            };
            let again = to.wrap(&keypair_aad(&id), &private)?;
            sqlx::query("UPDATE credential_keypairs SET kek_id = ?, nonce = ?, wrapped = ? WHERE id = ?")
                .bind(&again.key_id)
                .bind(&again.nonce)
                .bind(&again.ciphertext)
                .bind(&id)
                .execute(self.store.pool())
                .await?;
            moved += 1;
        }
        Ok((moved, left))
    }

    /// Before encryption at rest is turned off: logins, cards and bank details have to be gone,
    /// and everything else moves under `env` (`CEDAR_SECRET_KEY`), since the master key goes.
    /// With `only_check`, nothing moves: it only says whether it could.
    pub async fn before_encryption_off(&self, env: Option<&[u8; 32]>, only_check: bool) -> Result<(), AppError> {
        let sensitive: Vec<String> = sqlx::query_scalar("SELECT name FROM credentials WHERE kind IN ('login', 'card', 'bank') ORDER BY name")
            .fetch_all(self.store.pool())
            .await?;
        if !sensitive.is_empty() {
            return Err(AppError::EncryptionRequired(format!(
                "{} saved login{}, card{} or bank detail{} ({}) {} only kept while encryption is on. Remove {} in Settings → Credentials first, then turn encryption off.",
                sensitive.len(),
                plural(sensitive.len()),
                plural(sensitive.len()),
                plural(sensitive.len()),
                preview(&sensitive),
                if sensitive.len() == 1 { "is" } else { "are" },
                if sensitive.len() == 1 { "it" } else { "them" },
            )));
        }
        let Some(keys) = self.keys.as_deref() else { return Ok(()) };
        let kept: i64 = sqlx::query_scalar("SELECT (SELECT COUNT(*) FROM credential_keys) + (SELECT COUNT(*) FROM credential_keypairs)").fetch_one(self.store.pool()).await?;
        if kept == 0 {
            return Ok(());
        }
        let Some(env) = env else {
            return Err(AppError::Conflict(
                "the saved credentials and integration keys are encrypted under the master key, which goes when encryption is turned off. \
                 Set CEDAR_SECRET_KEY on the server and restart it so they can move under that key, or remove them first."
                    .into(),
            ));
        };
        if only_check {
            return Ok(());
        }
        let (_, left) = self.rewrap_to(keys, &Kek::new(env)).await?;
        if left > 0 {
            return Err(AppError::Conflict(format!("{left} saved credentials are under a key this server does not have, and would be lost")));
        }
        Ok(())
    }

    /// The key pair of `purpose` in use, made if there is none.
    async fn keypair(&self, purpose: &str) -> Result<(String, Vec<u8>, Zeroizing<Vec<u8>>)> {
        let keys = self.keyring()?;
        let row = sqlx::query("SELECT id, public, kek_id, nonce, wrapped FROM credential_keypairs WHERE purpose = ? AND retired_at IS NULL ORDER BY created_at DESC LIMIT 1")
            .bind(purpose)
            .fetch_optional(self.store.pool())
            .await?;
        if let Some(row) = row {
            let id: String = row.try_get("id")?;
            let wrapped = Wrapped { key_id: row.try_get("kek_id")?, nonce: row.try_get("nonce")?, ciphertext: row.try_get("wrapped")? };
            let private = keys.unwrap(&keypair_aad(&id), &wrapped)?;
            return Ok((id, row.try_get("public")?, private));
        }
        self.new_keypair(purpose).await
    }

    async fn new_keypair(&self, purpose: &str) -> Result<(String, Vec<u8>, Zeroizing<Vec<u8>>)> {
        let keys = self.keyring()?;
        let (alg, public, private) = match purpose {
            "seal" => {
                let pair = SealKeyPair::generate()?;
                (pq::SEAL_ALG, pair.public().to_vec(), pair.private()?)
            }
            _ => {
                let pair = SignKeyPair::generate()?;
                (pq::SIGN_ALG, pair.public(), Zeroizing::new(pair.private().to_vec()))
            }
        };
        let id = Uuid::new_v4().simple().to_string()[..16].to_string();
        let wrapped = keys.wrap(&keypair_aad(&id), &private)?;
        let now = now_ms();
        let mut tx = self.store.pool().begin().await?;
        sqlx::query("UPDATE credential_keypairs SET retired_at = ? WHERE purpose = ? AND retired_at IS NULL").bind(now).bind(purpose).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO credential_keypairs (id, purpose, alg, public, kek_id, nonce, wrapped, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&id)
            .bind(purpose)
            .bind(alg)
            .bind(&public)
            .bind(&wrapped.key_id)
            .bind(&wrapped.nonce)
            .bind(&wrapped.ciphertext)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok((id, public, private))
    }

    /// Replace the key pairs. What was sealed to the old sealing key no longer opens (clients
    /// fetch the key before each use), and old checkpoints still verify with the old signing key.
    pub async fn rotate_keypairs(&self, actor: &str) -> Result<Value, AppError> {
        self.keys()?;
        let (seal, ..) = self.new_keypair("seal").await?;
        let (sign, ..) = self.new_keypair("sign").await?;
        sqlx::query("DELETE FROM credential_keypairs WHERE purpose = 'seal' AND retired_at IS NOT NULL").execute(self.store.pool()).await?;
        self.log(audit::Entry::server("keys", "updated").actor(actor).detail(json!({ "sealing_key": seal, "signing_key": sign }))).await?;
        Ok(json!({ "sealing_key": seal, "signing_key": sign }))
    }

    /// The public key clients seal secrets to, with its id.
    pub async fn sealing_key(&self) -> Result<(String, Vec<u8>), AppError> {
        self.keys()?;
        let (id, public, _) = self.keypair("seal").await?;
        Ok((id, public))
    }

    /// What a client sealed to the sealing key `key_id`.
    pub async fn open_sealed(&self, key_id: &str, enc: &[u8], ciphertext: &[u8]) -> Result<Zeroizing<Vec<u8>>, AppError> {
        self.keys()?;
        let (id, public, private) = self.keypair("seal").await?;
        if id != key_id {
            return Err(AppError::Conflict("that was sealed to a key this server no longer uses; fetch /v1/credentials/sealing-key again".into()));
        }
        let pair = SealKeyPair::from_private(&private, &public)?;
        pair.open(SEAL_INFO, key_id.as_bytes(), &pq::Sealed { enc: enc.to_vec(), ciphertext: ciphertext.to_vec() })
            .map_err(|e| AppError::BadRequest(format!("the sealed secret does not open: {e}")))
    }

    /// The signing key pair, for the log's checkpoints.
    pub(crate) async fn signing_key(&self) -> Result<(String, SignKeyPair)> {
        let (id, _, private) = self.keypair("sign").await?;
        Ok((id, SignKeyPair::from_private(&private)?))
    }

    /// The public halves of every signing key whose private half this server's keys open: a key
    /// somebody wrote into the table without them is not among these.
    pub(crate) async fn signing_publics(&self) -> Result<BTreeMap<String, Vec<u8>>> {
        let keys = self.keyring()?;
        let rows = sqlx::query("SELECT id, public, kek_id, nonce, wrapped FROM credential_keypairs WHERE purpose = 'sign'").fetch_all(self.store.pool()).await?;
        let mut out = BTreeMap::new();
        for row in rows {
            let id: String = row.try_get("id")?;
            let wrapped = Wrapped { key_id: row.try_get("kek_id")?, nonce: row.try_get("nonce")?, ciphertext: row.try_get("wrapped")? };
            let Ok(private) = keys.unwrap(&keypair_aad(&id), &wrapped) else { continue };
            let Ok(pair) = SignKeyPair::from_private(&private) else { continue };
            let public: Vec<u8> = row.try_get("public")?;
            if pair.public() == public {
                out.insert(id, public);
            }
        }
        Ok(out)
    }

    // -- the log ----------------------------------------------------------------------------

    /// Write `entry` to the log, and sign the log's head every [`audit::CHECKPOINT_EVERY`]
    /// entries.
    pub(crate) async fn log(&self, entry: audit::Entry) -> Result<()> {
        let seq = self.audit.append(entry).await?;
        if seq % audit::CHECKPOINT_EVERY == 0 {
            if let Err(e) = self.checkpoint().await {
                tracing::warn!(error = %format!("{e:#}"), "could not sign the credentials log");
            }
        }
        Ok(())
    }

    /// Sign the head of the log, unless it is signed already. Returns the entry signed.
    pub async fn checkpoint(&self) -> Result<Option<i64>> {
        if !self.available() {
            return Ok(None);
        }
        let Some((seq, hash)) = self.audit.head().await? else { return Ok(None) };
        if self.audit.has_checkpoint(seq).await? {
            return Ok(Some(seq));
        }
        let (key_id, pair) = self.signing_key().await?;
        let signature = pair.sign(&audit::checkpoint_message(seq, &hash))?;
        self.audit.put_checkpoint(seq, &hash, &key_id, &signature).await?;
        Ok(Some(seq))
    }

    /// Check the whole log: every entry's hash, the chain, and every checkpoint's signature.
    pub async fn verify_log(&self) -> Result<audit::Verdict> {
        let keys = if self.available() { self.signing_publics().await? } else { BTreeMap::new() };
        self.audit.verify(&keys).await
    }

    fn check_kind(&self, kind: Kind) -> Result<(), AppError> {
        if kind.sensitive() && !self.encrypted {
            return Err(AppError::EncryptionRequired(ENCRYPTION_REQUIRED.into()));
        }
        Ok(())
    }
}

/// Why a login is refused without encryption at rest, as the app shows it.
pub const ENCRYPTION_REQUIRED: &str = "Logins, cards and bank details are only kept while encryption is turned on (Settings → Encryption). \
     Without it, the key that opens them sits on the server beside the database, so a copy of the disk or of a backup would give them away. \
     With it, they open only after somebody has unlocked Cedar with the password. API keys can be saved either way.";

/// The field a slot's value is kept in.
const SLOT_FIELD: &str = "value";

const SELECT: &str = "SELECT id, owner, slot, kind, name, label, meta, policy, created_at, updated_at, last_used_at, expires_at FROM credentials";

fn scope_for(owner: &str) -> &'static str {
    if owner == SERVER { "server" } else { "mine" }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

fn preview(names: &[String]) -> String {
    let mut shown = names.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
    if names.len() > 5 {
        shown.push_str(", …");
    }
    shown
}

fn key_aad(id: Uuid) -> Vec<u8> {
    format!("cedar-credential-key:v1:{id}").into_bytes()
}

fn field_aad(id: Uuid, field: &str) -> Vec<u8> {
    format!("cedar-credential-field:v1:{id}:{field}").into_bytes()
}

fn keypair_aad(id: &str) -> Vec<u8> {
    format!("cedar-credential-keypair:v1:{id}").into_bytes()
}

async fn insert_key(tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>, id: Uuid, wrapped: &Wrapped) -> Result<()> {
    sqlx::query("INSERT INTO credential_keys (credential_id, recipient, alg, key_id, nonce, wrapped) VALUES (?, ?, ?, ?, ?, ?)")
        .bind(id.to_string())
        .bind(KEK_RECIPIENT)
        .bind(ALG)
        .bind(&wrapped.key_id)
        .bind(&wrapped.nonce)
        .bind(&wrapped.ciphertext)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn put_field(tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>, id: Uuid, item: &ItemKey, field: &str, value: &[u8], now: i64) -> Result<()> {
    let (nonce, ciphertext) = item.seal(&field_aad(id, field), value)?;
    sqlx::query(
        "INSERT INTO credential_fields (credential_id, field, alg, nonce, ciphertext, updated_at) VALUES (?, ?, ?, ?, ?, ?) \
         ON CONFLICT (credential_id, field) DO UPDATE SET alg = excluded.alg, nonce = excluded.nonce, ciphertext = excluded.ciphertext, updated_at = excluded.updated_at",
    )
    .bind(id.to_string())
    .bind(field)
    .bind(ALG)
    .bind(nonce)
    .bind(ciphertext)
    .bind(now)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

fn bad(message: impl Into<String>) -> AppError {
    AppError::BadRequest(message.into())
}

/// A name the model and the API use: lowercase letters, digits, `-` and `_`.
pub fn check_name(raw: &str) -> Result<String, AppError> {
    let name = raw.trim().to_ascii_lowercase();
    let ok = !name.is_empty()
        && name.len() <= MAX_NAME
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        && name.chars().next().is_some_and(|c| c.is_ascii_alphanumeric());
    if !ok {
        return Err(bad(format!("name is 1 to {MAX_NAME} lowercase letters, digits, '-' or '_', starting with a letter or digit")));
    }
    Ok(name)
}

/// A name made from whatever a title is, for imports: `My Bank (joint)` becomes `my-bank-joint`.
pub fn name_from(title: &str) -> String {
    let mut name = String::new();
    for c in title.trim().chars() {
        if c.is_ascii_alphanumeric() {
            name.push(c.to_ascii_lowercase());
        } else if !name.is_empty() && !name.ends_with('-') {
            name.push('-');
        }
    }
    let name: String = name.trim_end_matches('-').chars().take(MAX_NAME).collect();
    let name = name.trim_end_matches('-').to_string();
    if name.is_empty() { "credential".into() } else { name }
}

fn check_label(raw: &str) -> Result<String, AppError> {
    let label: String = raw.trim().chars().filter(|c| !c.is_control()).collect();
    if label.chars().count() > MAX_LABEL {
        return Err(bad(format!("label is longer than {MAX_LABEL} characters")));
    }
    Ok(label)
}

fn check_meta(meta: Map<String, Value>) -> Result<Map<String, Value>, AppError> {
    if meta.len() > MAX_META {
        return Err(bad(format!("about has at most {MAX_META} entries")));
    }
    let mut out = Map::new();
    for (key, value) in meta {
        let Some(text) = value.as_str() else { return Err(bad(format!("about.{key} must be text"))) };
        if key.is_empty() || key.len() > MAX_FIELD_NAME || text.chars().count() > MAX_META_VALUE {
            return Err(bad(format!("about.{key} is too long")));
        }
        let text: String = text.chars().filter(|c| !c.is_control() || *c == '\n').collect();
        if !text.trim().is_empty() {
            out.insert(key, Value::String(text.trim().to_string()));
        }
    }
    Ok(out)
}

fn check_field(field: &str, value: &str) -> Result<(), AppError> {
    let ok = !field.is_empty() && field.len() <= MAX_FIELD_NAME && field.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if !ok {
        return Err(bad(format!("field names are 1 to {MAX_FIELD_NAME} lowercase letters, digits or '_': {field:?}")));
    }
    if value.is_empty() || value.len() > MAX_VALUE || value.contains('\0') {
        return Err(bad(format!("the value of {field} is empty, malformed, or longer than {MAX_VALUE} bytes")));
    }
    if field == totp::FIELD {
        totp::now(value).map_err(|e| bad(format!("totp is not a one-time code secret (base32, or an otpauth:// link): {e}")))?;
    }
    Ok(())
}

/// A host as a policy keeps it: lowercase, without scheme, port or path.
pub fn check_host(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let with_scheme = if raw.contains("://") { raw.to_string() } else { format!("https://{raw}") };
    let url = reqwest::Url::parse(&with_scheme).ok()?;
    let host = url.host_str()?.trim_end_matches('.').to_ascii_lowercase();
    // A name with a dot in it: not `localhost`, not an address of this network.
    let named = host.contains('.') && host.parse::<std::net::IpAddr>().is_err() && !host.starts_with('[');
    (named && host.len() <= 253).then_some(host)
}

fn check_policy(kind: Kind, current: Option<&Policy>, input: PolicyInput) -> Result<Policy, AppError> {
    let mut policy = current.cloned().unwrap_or_else(|| Policy {
        hosts: Vec::new(),
        uses: kind.default_uses(),
        approval: kind.default_approval(),
        inject: None,
        tools: None,
    });
    if let Some(hosts) = input.hosts {
        if hosts.len() > MAX_HOSTS {
            return Err(bad(format!("at most {MAX_HOSTS} hosts")));
        }
        policy.hosts = hosts
            .iter()
            .filter(|h| !h.trim().is_empty())
            .map(|h| check_host(h).ok_or_else(|| bad(format!("{h:?} is not a public host name like api.example.com"))))
            .collect::<Result<_, _>>()?;
        policy.hosts.dedup();
    }
    if let Some(uses) = input.uses {
        policy.uses = uses;
        policy.uses.dedup();
    }
    if let Some(approval) = input.approval {
        policy.approval = approval;
    }
    if let Some(inject) = input.inject {
        match &inject {
            Inject::Header { name, prefix } => {
                let token = !name.is_empty() && name.len() <= 64 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
                if !token || prefix.len() > 32 || prefix.chars().any(|c| c.is_control()) {
                    return Err(bad("inject.header needs a header name, and a prefix of at most 32 characters"));
                }
                if ["host", "content-length", "transfer-encoding", "connection"].contains(&name.to_ascii_lowercase().as_str()) {
                    return Err(bad(format!("a credential can't be sent as the {name} header")));
                }
            }
            Inject::Query { name } => {
                if name.is_empty() || name.len() > 64 || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.') {
                    return Err(bad("inject.query needs a parameter name"));
                }
            }
            Inject::Basic => {}
        }
        policy.inject = Some(inject);
    }
    if let Some(tools) = input.tools {
        if tools.len() > 32 || tools.iter().any(|t| t.is_empty() || t.len() > 128) {
            return Err(bad("tools is a list of at most 32 tool names"));
        }
        policy.tools = (!tools.is_empty()).then_some(tools);
    }
    // Typed or sent somewhere: it has to say where, or it could be typed anywhere.
    if policy.uses.iter().any(|u| matches!(u, Use::Type | Use::Request)) && policy.hosts.is_empty() {
        return Err(bad("name at least one host this credential belongs to (hosts): it is only typed or sent there"));
    }
    // What needs the most care is never handed to a tool's code.
    if kind.sensitive() && policy.uses.contains(&Use::Env) {
        return Err(bad("logins, cards and bank details are never handed to a tool as a variable"));
    }
    Ok(policy)
}

/// The host of an http(s) address, lowercase.
pub fn host_of(url: &str) -> Option<String> {
    reqwest::Url::parse(url)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .and_then(|u| u.host_str().map(|h| h.trim_end_matches('.').to_ascii_lowercase()))
}

/// Whether `url` is an https address on `host` or a host below it. Never plain http: a
/// credential typed or sent there could be read on the way.
pub fn on_host(url: &str, host: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else { return false };
    if parsed.scheme() != "https" {
        return false;
    }
    let Some(on) = parsed.host_str().map(|h| h.trim_end_matches('.').to_ascii_lowercase()) else { return false };
    on == host || on.ends_with(&format!(".{host}"))
}

/// A run's way to the broker; the token stops working when the run's context goes.
struct BrokerEnv {
    env: Vec<(String, String)>,
    broker: Arc<broker::Broker>,
    run_id: Uuid,
}

impl Drop for BrokerEnv {
    fn drop(&mut self) {
        self.broker.forget_run(self.run_id);
    }
}

/// A run's way to its owner's credentials.
#[derive(Clone)]
pub struct CredentialsContext {
    pub credentials: Credentials,
    /// Makes requests with them (`api_request`), and gives code in the sandbox its way to ask.
    pub broker: Arc<broker::Broker>,
    pub owner: String,
    pub run_id: Option<Uuid>,
    /// Values this run used, to take out of whatever a tool returns afterwards.
    pub used: Arc<std::sync::Mutex<Vec<Zeroizing<String>>>>,
    broker_env: Arc<std::sync::OnceLock<BrokerEnv>>,
}

impl CredentialsContext {
    pub fn new(credentials: Credentials, broker: Arc<broker::Broker>, owner: String, run_id: Option<Uuid>) -> Self {
        Self { credentials, broker, owner, run_id, used: Arc::default(), broker_env: Arc::default() }
    }

    /// The variables this run's commands get to reach the broker: made once, and good until the
    /// run's context is dropped. Empty without a broker listener, or outside a run.
    pub fn broker_env(&self) -> Vec<(String, String)> {
        let Some(run_id) = self.run_id else { return Vec::new() };
        self.broker_env
            .get_or_init(|| BrokerEnv { env: self.broker.env_for(&self.owner, run_id), broker: self.broker.clone(), run_id })
            .env
            .clone()
    }

    /// Remember a value this run used, so [`Self::scrub`] takes it out from now on.
    pub fn note_used(&self, value: &Zeroizing<String>) {
        // Not a short one: taking "1234" out of every page would garble them, and says little.
        if value.len() < 6 {
            return;
        }
        let mut used = self.used.lock().unwrap();
        if !used.iter().any(|v| v.as_str() == value.as_str()) {
            used.push(value.clone());
        }
    }

    /// `text` without any value this run used.
    pub fn scrub(&self, text: &str) -> String {
        let used = self.used.lock().unwrap();
        if !used.iter().any(|v| text.contains(v.as_str())) {
            return text.to_string();
        }
        let mut out = text.to_string();
        for value in used.iter() {
            out = out.replace(value.as_str(), SCRUBBED);
        }
        out
    }
}

/// What stands in for a saved credential wherever a tool's output shows it.
pub const SCRUBBED: &str = "[saved credential]";

/// How many credentials the prompt lists; an owner with more reads the rest with
/// `saved_credentials`.
const NOTE_MAX: usize = 40;

/// The note that tells the model which credentials its owner saved. Empty when there are none.
pub fn note(credentials: &[Credential]) -> String {
    if credentials.is_empty() {
        return String::new();
    }
    let mut note = String::from(
        "Saved credentials: the user keeps these for you to use. You never see their values and \
         must not ask for them. To sign in on a website, use the browser's type with `secret` set \
         to \"name/field\" (the username is in what saved_credentials tells you and is typed as \
         ordinary text; a field named totp types the current one-time code). To call an API with \
         a key, use api_request with `credential`. Each is only used on its own hosts:",
    );
    for c in credentials.iter().take(NOTE_MAX) {
        note.push_str(&format!("\n- {} ({})", c.name, c.kind.as_str().replace('_', " ")));
        if !c.label.is_empty() {
            note.push_str(&format!(": {}", c.label));
        }
        if !c.policy.hosts.is_empty() {
            note.push_str(&format!(", on {}", c.policy.hosts.join(", ")));
        }
        note.push_str(&format!(", fields: {}", c.fields.join(", ")));
    }
    if credentials.len() > NOTE_MAX {
        note.push_str(&format!("\n({} more: see saved_credentials)", credentials.len() - NOTE_MAX));
    }
    note
}

