//! Encryption at rest, and the lock in front of it.
//!
//! With a key file beside the database (see [`cedar_vault::Vault`]) the database is encrypted and
//! the server starts **locked**: it answers health checks, says that it is locked, takes an
//! unlock, and refuses everything else with `423`. No run, schedule or webhook works until the
//! password, the recovery key or an enrolled device's key has opened the key file. From then on
//! the master key is in this process's memory until it is locked again or stops.
//!
//! Locking, turning encryption on or off and rotating the master key all end the same way: the
//! server shuts down as it does on SIGTERM and starts itself afresh ([`cedar_vault::restart`]), so nothing
//! that ran before is left holding the key.
//!
//! | Route | Who | What |
//! |---|---|---|
//! | `GET /v1/vault` | any key | whether encryption is on, whether it is locked, the devices |
//! | `POST /v1/vault` | admin | turn it on with a password; answers the recovery key, once |
//! | `POST /v1/vault/unlock` | any key | unlock (or, when unlocked, check a password or key) |
//! | `POST /v1/vault/lock` | admin | lock now |
//! | `PUT /v1/vault/password` | admin | change the password, proving the old one or the recovery key |
//! | `POST /v1/vault/rotate` | admin | replace the master key, proving the password; answers a new recovery key, once |
//! | `POST /v1/vault/devices` | any key | enroll a device, proving the password; answers its key, once |
//! | `DELETE /v1/vault/devices/{id}` | admin | remove a device |
//! | `DELETE /v1/vault` | admin | turn encryption off, proving the password |
//! | `GET /v1/vault/keys/chat` | admin or service | the key of the database of the chat in front |
//! | `PUT /v1/vault/keys/chat` | admin or service | note that this database is encrypted now or, proving the password, about to be decrypted |

use crate::api::AppState;
use crate::auth::{self, Admin, AuthKeys, Service};
use crate::config::Config;
use crate::error::AppError;
use anyhow::{Context, Result};
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, post, put};
use axum::{middleware, Extension, Json, Router};
use cedar_vault::{Credential, KdfParams, MasterKey, UnlockError, Vault};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

/// Wrong attempts that cost nothing; after them each one doubles the wait, up to [`MAX_WAIT`].
const FREE_ATTEMPTS: u32 = 5;
const MAX_WAIT: Duration = Duration::from_secs(60);

/// What to do once the server has shut down, before it starts afresh.
enum After {
    /// Turn encryption off: decrypt the database and remove the key file.
    Decrypt,
}

struct Open {
    vault: Vault,
    master: MasterKey,
}

/// The key file and the master key while unlocked, and the switch that restarts the server.
pub struct VaultCtl {
    /// Where the key file is or would be; `None` for an in-memory database, which can't be
    /// encrypted.
    keys_path: Option<PathBuf>,
    open: Mutex<Option<Open>>,
    kdf: KdfParams,
    guard: Guard,
    restart: CancellationToken,
    after: Mutex<Option<After>>,
}

impl VaultCtl {
    /// No encryption, and none to be turned on (tests, in-memory databases).
    pub fn off() -> Self {
        Self::new(None, None)
    }

    pub fn new(keys_path: Option<PathBuf>, open: Option<(Vault, MasterKey)>) -> Self {
        // A proof from an earlier time says nothing while encryption is on (or on again).
        if let (Some(path), true) = (&keys_path, open.is_some()) {
            let _ = std::fs::remove_file(off_path(path));
        }
        Self {
            keys_path,
            open: Mutex::new(open.map(|(vault, master)| Open { vault, master })),
            kdf: KdfParams::default(),
            guard: Guard::default(),
            restart: CancellationToken::new(),
            after: Mutex::new(None),
        }
    }

    /// Weaker password stretching, for tests.
    pub fn with_kdf(mut self, kdf: KdfParams) -> Self {
        self.kdf = kdf;
        self
    }

    pub fn enabled(&self) -> bool {
        self.open.lock().unwrap().is_some()
    }

    /// Resolves when a request asked for something that needs the server to start afresh.
    pub async fn restart_requested(&self) {
        self.restart.cancelled().await
    }

    pub fn restarting(&self) -> bool {
        self.restart.is_cancelled()
    }

    /// Encryption is being turned off: the restart decrypts what is encrypted.
    pub fn disabling(&self) -> bool {
        matches!(*self.after.lock().unwrap(), Some(After::Decrypt))
    }

    /// Something encrypted couldn't be decrypted: restart with encryption still on, key kept.
    pub fn keep_encrypted(&self) {
        self.after.lock().unwrap().take();
    }

    /// The last step before the restart, with the database closed: what turning encryption off
    /// left to do.
    pub async fn before_restart(&self, database_url: &str) -> Result<()> {
        let Some(After::Decrypt) = self.after.lock().unwrap().take() else {
            return Ok(());
        };
        let Some(mut open) = self.open.lock().unwrap().take() else {
            return Ok(());
        };
        // If this stops after the database is plain and before the key file is gone, the next
        // start finds it plain, and may.
        open.vault.set_may_be_plain(&open.master, cedar_vault::CEDAR_DB, true)?;
        // The chat in front decrypts its own database only on this (see `DbKey::off_proof`), and
        // nobody can make it once the key is gone, so it comes first.
        if let Some(keys) = &self.keys_path {
            let path = off_path(keys);
            // One per line: a chat that has not caught up with a rotation has an earlier key.
            let mut keys = open.vault.previous_keys(&open.master, cedar_vault::CHAT_DB)?;
            keys.push(open.master.db_key(cedar_vault::CHAT_DB));
            let proofs: Vec<String> = keys.iter().map(|k| k.off_proof()).collect();
            std::fs::write(&path, proofs.join("\n")).with_context(|| format!("writing {}", path.display()))?;
        }
        if let Some(path) = cedar_vault::db::db_path(database_url)? {
            tracing::info!(database = %path.display(), "decrypting the database");
            cedar_vault::db::decrypt_file(&path, &open.master.db_key(cedar_vault::CEDAR_DB)).await?;
        }
        // Only now: a failure above leaves the database encrypted and the key file to open it.
        open.vault.delete()
    }

    fn status(&self) -> Value {
        let open = self.open.lock().unwrap();
        let mut status = json!({
            "available": self.keys_path.is_some(),
            "enabled": open.is_some(),
            "locked": false,
            "devices": open.as_ref().map(|o| o.vault.devices()).unwrap_or_default(),
        });
        // Not a secret: all it does is convince a chat that still has the key.
        if let (None, Some(keys)) = (open.as_ref(), &self.keys_path) {
            if let Ok(proofs) = std::fs::read_to_string(off_path(keys)) {
                status["chat_off_proofs"] = json!(proofs.lines().collect::<Vec<_>>());
            }
        }
        // So that a chat which missed the restart after a rotation notices it.
        if let Some(open) = open.as_ref() {
            status["chat_key_id"] = json!(open.master.db_key(cedar_vault::CHAT_DB).id());
        }
        status
    }

    /// The master key, if `credential` opens the key file. Wrong ones are slowed down.
    async fn verify(&self, credential: Credential) -> Result<MasterKey, AppError> {
        let vault = self.open.lock().unwrap().as_ref().map(|o| o.vault.clone()).ok_or_else(not_enabled)?;
        self.guard.unlock(vault, credential).await
    }

    /// Change the key file, or ask for the restart that does: one at a time, and none once a
    /// restart is under way. `f` uses the master key it finds, which may be newer than the one its
    /// caller verified a password with.
    fn change<T>(&self, f: impl FnOnce(&mut Open) -> Result<T>) -> Result<T, AppError> {
        let mut open = self.open.lock().unwrap();
        if self.restarting() {
            return Err(AppError::Conflict("cedar is restarting; try again in a moment".into()));
        }
        let open = open.as_mut().ok_or_else(not_enabled)?;
        Ok(f(open)?)
    }
}

/// Where the proof that encryption was turned off is kept, for the chat in front: beside where the
/// key file was.
fn off_path(keys: &std::path::Path) -> PathBuf {
    let mut name = keys.file_name().unwrap_or_default().to_os_string();
    name.push(".off");
    keys.with_file_name(name)
}

fn not_enabled() -> AppError {
    AppError::Conflict("encryption is not turned on".into())
}

/// Slows guessing: one password check at a time (each takes tens of megabytes), and after
/// [`FREE_ATTEMPTS`] wrong ones a wait that doubles. Counted for the server as a whole, since
/// whoever guesses can come from any address; a right answer clears it.
#[derive(Default)]
struct Guard {
    gate: tokio::sync::Mutex<()>,
    state: Mutex<(u32, Option<Instant>)>,
}

impl Guard {
    async fn unlock(&self, vault: Vault, credential: Credential) -> Result<MasterKey, AppError> {
        let _one_at_a_time = self.gate.lock().await;
        if let Some(until) = self.state.lock().unwrap().1 {
            let left = until.saturating_duration_since(Instant::now());
            if !left.is_zero() {
                return Err(AppError::TooManyRequests(format!(
                    "too many wrong attempts; try again in {} s",
                    left.as_secs().max(1)
                )));
            }
        }
        let result = tokio::task::spawn_blocking(move || vault.unlock(&credential))
            .await
            .map_err(|e| AppError::Internal(e.into()))?;
        let mut state = self.state.lock().unwrap();
        match result {
            Ok(master) => {
                *state = (0, None);
                Ok(master)
            }
            Err(UnlockError::Wrong) => {
                state.0 += 1;
                if state.0 >= FREE_ATTEMPTS {
                    let wait = Duration::from_secs(1u64 << (state.0 - FREE_ATTEMPTS).min(6)).min(MAX_WAIT);
                    state.1 = Some(Instant::now() + wait);
                }
                tracing::warn!(wrong_attempts = state.0, "an unlock attempt failed");
                Err(AppError::WrongCredential)
            }
            Err(UnlockError::Other(e)) => Err(AppError::Internal(e)),
        }
    }
}

/// What a request proves it may unlock with: exactly one of the three.
#[derive(Deserialize, Default)]
struct Proof {
    password: Option<String>,
    recovery_key: Option<String>,
    device_id: Option<String>,
    device_secret: Option<String>,
}

impl Proof {
    fn credential(self) -> Result<Credential, AppError> {
        match (self.password, self.recovery_key, self.device_id, self.device_secret) {
            (Some(p), None, None, None) => Ok(Credential::Password(p)),
            (None, Some(r), None, None) => Ok(Credential::Recovery(r)),
            (None, None, Some(id), Some(secret)) => Ok(Credential::Device { id, secret }),
            _ => Err(AppError::BadRequest(
                "give one of: password, recovery_key, or device_id with device_secret".into(),
            )),
        }
    }

    /// For what changes who can unlock, or whether anyone has to: the password or the recovery
    /// key. A device's key only unlocks, so that a device that is removed (a phone that was lost)
    /// can't have enrolled another, or changed the password, to come back with.
    fn owner_credential(self) -> Result<Credential, AppError> {
        match self.credential()? {
            Credential::Device { .. } => Err(AppError::BadRequest(
                "a device can only unlock; give the password or the recovery key".into(),
            )),
            credential => Ok(credential),
        }
    }
}

type Body<T> = Result<Json<T>, JsonRejection>;

fn admin_only(admin: Admin) -> Result<(), AppError> {
    if admin.0 {
        Ok(())
    } else {
        Err(AppError::Forbidden("this API key may not manage encryption (see CEDAR_ADMIN_KEYS)"))
    }
}

/// The routes of an unlocked (or unencrypted) server, for under `/v1`.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/vault", get(status).post(enable).delete(disable))
        .route("/vault/unlock", post(check))
        .route("/vault/lock", post(lock))
        .route("/vault/password", put(set_password))
        .route("/vault/rotate", post(rotate))
        .route("/vault/devices", post(add_device))
        .route("/vault/devices/{id}", delete(remove_device))
        .route("/vault/keys/chat", get(chat_key).put(chat_state))
}

async fn status(State(state): State<AppState>) -> Json<Value> {
    Json(state.vault.status())
}

#[derive(Deserialize)]
struct EnableBody {
    password: String,
    /// The recovery key to use instead of a new one.
    recovery_key: Option<String>,
}

async fn enable(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    body: Body<EnableBody>,
) -> Result<(StatusCode, Json<Value>), AppError> {
    admin_only(admin)?;
    let Json(body) = body?;
    let vault = &state.vault;
    let path = vault.keys_path.clone().ok_or_else(|| {
        AppError::Conflict("this server keeps its database in memory, which can't be encrypted".into())
    })?;
    if vault.enabled() || path.exists() {
        return Err(AppError::Conflict("encryption is already turned on".into()));
    }
    let kdf = vault.kdf;
    let recovery_key = tokio::task::spawn_blocking(move || {
        Vault::create(&path, &body.password, body.recovery_key.as_deref(), kdf).map(|(_, _, recovery)| recovery)
    })
    .await
    .map_err(|e| AppError::Internal(e.into()))?
    .map_err(|e| AppError::BadRequest(format!("{e:#}")))?;
    tracing::info!("encryption turned on; restarting locked");
    // The key file is there, so the next start is locked, and the unlock after it encrypts the
    // database (see `Store::connect_keyed`).
    vault.restart.cancel();
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "enabled": true, "locked": true, "recovery_key": recovery_key })),
    ))
}

/// On an unlocked server an unlock changes nothing, but still says whether the password or key
/// is right, so a client can check one, and a chat in front can pass an unlock on blindly.
async fn check(State(state): State<AppState>, body: Body<Proof>) -> Result<Json<Value>, AppError> {
    let Json(proof) = body?;
    if state.vault.enabled() {
        state.vault.verify(proof.credential()?).await?;
    }
    Ok(Json(json!({ "enabled": state.vault.enabled(), "locked": false })))
}

async fn lock(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
) -> Result<(StatusCode, Json<Value>), AppError> {
    admin_only(admin)?;
    if !state.vault.enabled() {
        return Err(not_enabled());
    }
    tracing::info!("locking");
    state.vault.restart.cancel();
    Ok((StatusCode::ACCEPTED, Json(json!({ "enabled": true, "locked": true }))))
}

#[derive(Deserialize)]
struct PasswordBody {
    new_password: String,
    #[serde(flatten)]
    proof: Proof,
}

async fn set_password(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    body: Body<PasswordBody>,
) -> Result<Json<Value>, AppError> {
    admin_only(admin)?;
    let Json(body) = body?;
    if body.new_password.chars().count() < cedar_vault::MIN_PASSWORD_CHARS {
        return Err(AppError::BadRequest(format!(
            "the password needs at least {} characters",
            cedar_vault::MIN_PASSWORD_CHARS
        )));
    }
    state.vault.verify(body.proof.owner_credential()?).await?;
    let vault = state.vault.clone();
    // Stretching the new password takes as long as checking one.
    tokio::task::spawn_blocking(move || {
        let kdf = vault.kdf;
        vault.change(|open| {
            open.vault.set_kdf(kdf);
            open.vault.set_password(&open.master, &body.new_password)
        })
    })
    .await
    .map_err(|e| AppError::Internal(e.into()))??;
    tracing::info!("the password was changed");
    Ok(Json(json!({ "changed": true })))
}

#[derive(Deserialize)]
struct RotateBody {
    /// Left out, the password stays the one given as proof.
    new_password: Option<String>,
    #[serde(flatten)]
    proof: Proof,
}

/// Replace the master key: for when an old password, recovery key or device may be in the wrong
/// hands together with a copy of the key file, which a new password does nothing about. The key
/// file changes here; cedar restarts locked, and the unlock after that encrypts everything again
/// (see `server::serve`).
async fn rotate(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    body: Body<RotateBody>,
) -> Result<(StatusCode, Json<Value>), AppError> {
    admin_only(admin)?;
    let Json(body) = body?;
    let password = body.new_password.or_else(|| body.proof.password.clone()).ok_or_else(|| {
        AppError::BadRequest("give a new_password: a recovery key can't be kept through a rotation".into())
    })?;
    if password.chars().count() < cedar_vault::MIN_PASSWORD_CHARS {
        return Err(AppError::BadRequest(format!(
            "the password needs at least {} characters",
            cedar_vault::MIN_PASSWORD_CHARS
        )));
    }
    state.vault.verify(body.proof.owner_credential()?).await?;
    let vault = state.vault.clone();
    let recovery_key = tokio::task::spawn_blocking(move || {
        let kdf = vault.kdf;
        vault.change(|open| {
            open.vault.set_kdf(kdf);
            let (master, recovery) = open.vault.rotate(&open.master, &password)?;
            open.master = master;
            vault.restart.cancel();
            Ok(recovery)
        })
    })
    .await
    .map_err(|e| AppError::Internal(e.into()))??;
    tracing::info!("the master key was replaced; restarting locked");
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "enabled": true, "locked": true, "recovery_key": recovery_key })),
    ))
}

#[derive(Deserialize)]
struct DeviceBody {
    name: String,
    #[serde(flatten)]
    proof: Proof,
}

/// Any key may enroll a device, because the password it has to come with is what counts.
async fn add_device(State(state): State<AppState>, body: Body<DeviceBody>) -> Result<Json<Value>, AppError> {
    let Json(body) = body?;
    state.vault.verify(body.proof.owner_credential()?).await?;
    let (id, secret) = state.vault.change(|open| open.vault.add_device(&open.master, &body.name))?;
    tracing::info!(device = %id, "a device was enrolled to unlock");
    Ok(Json(json!({ "device_id": id, "device_secret": secret })))
}

async fn remove_device(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    admin_only(admin)?;
    if state.vault.change(|open| open.vault.remove_device(&id))? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(AppError::NotFound("no such device"))
    }
}

async fn disable(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    body: Body<Proof>,
) -> Result<(StatusCode, Json<Value>), AppError> {
    admin_only(admin)?;
    let Json(proof) = body?;
    state.vault.verify(proof.owner_credential()?).await?;
    state.vault.change(|_| {
        *state.vault.after.lock().unwrap() = Some(After::Decrypt);
        state.vault.restart.cancel();
        Ok(())
    })?;
    tracing::info!("encryption turned off; restarting to decrypt the database");
    Ok((StatusCode::ACCEPTED, Json(json!({ "enabled": false, "locked": false }))))
}

/// The chat in front keeps its own database, encrypted under a key of its own that only an
/// unlocked cedar can give it. A key that may read every user's runs anyway may have it.
async fn chat_key(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    Extension(service): Extension<Service>,
) -> Result<Json<Value>, AppError> {
    chat_only(admin, service)?;
    let open = state.vault.open.lock().unwrap();
    let open = open.as_ref().ok_or(AppError::NotFound("encryption is not turned on"))?;
    Ok(Json(json!({
        "key": open.master.db_key(cedar_vault::CHAT_DB).to_hex().as_str(),
        "may_be_plain": open.vault.may_be_plain(&open.master, cedar_vault::CHAT_DB),
        "previous_keys": open.vault.previous_keys(&open.master, cedar_vault::CHAT_DB)?.iter().map(|k| k.to_hex().to_string()).collect::<Vec<_>>(),
    })))
}

fn chat_only(admin: Admin, service: Service) -> Result<(), AppError> {
    if admin.0 || service.0 {
        return Ok(());
    }
    Err(AppError::Forbidden(
        "only an admin or service key gets the chat's database key (see CEDAR_ADMIN_KEYS, CEDAR_SERVICE_KEYS)",
    ))
}

#[derive(Deserialize)]
struct ChatStateBody {
    encrypted: bool,
    /// Under which key ([`cedar_vault::DbKey::id`]).
    key_id: Option<String>,
    #[serde(flatten)]
    proof: Proof,
}

/// The chat says that its database is encrypted now, so that a plain one is refused from here on
/// and, if it is under the current key, those from before a rotation can go;
/// or, with the password, that it is about to decrypt it (see [`Vault::may_be_plain`]).
async fn chat_state(
    State(state): State<AppState>,
    Extension(admin): Extension<Admin>,
    Extension(service): Extension<Service>,
    body: Body<ChatStateBody>,
) -> Result<Json<Value>, AppError> {
    chat_only(admin, service)?;
    let Json(body) = body?;
    if !body.encrypted {
        state.vault.verify(body.proof.owner_credential()?).await?;
    }
    state.vault.change(|open| {
        // Not on the word of a chat that got its key before a rotation and says so after it: the
        // earlier key is then the only one that opens its database.
        if body.encrypted && body.key_id == Some(open.master.db_key(cedar_vault::CHAT_DB).id()) {
            open.vault.forget_previous_keys(cedar_vault::CHAT_DB)?;
        }
        open.vault.set_may_be_plain(&open.master, cedar_vault::CHAT_DB, !body.encrypted)
    })?;
    Ok(Json(json!({ "may_be_plain": !body.encrypted })))
}

// -- locked ---------------------------------------------------------------------------------

/// The password or recovery key in `CEDAR_UNLOCK_FILE`, tried at start. `None` (with a warning)
/// if there is no such setting or it opens nothing: the server then starts locked.
pub fn unlock_from_file(cfg: &Config, vault: &Vault) -> Option<MasterKey> {
    let path = cfg.unlock_file.as_ref()?;
    let text = match std::fs::read_to_string(path) {
        Ok(t) => cedar_vault::zeroize::Zeroizing::new(t),
        Err(e) => {
            tracing::warn!(file = %path.display(), error = %e, "CEDAR_UNLOCK_FILE can't be read; starting locked");
            return None;
        }
    };
    let text = text.trim();
    // A recovery key never unlocks as a password and the other way round, so try both.
    for credential in [Credential::Recovery(text.to_string()), Credential::Password(text.to_string())] {
        match vault.unlock(&credential) {
            Ok(master) => {
                tracing::warn!(file = %path.display(), "unlocked with CEDAR_UNLOCK_FILE: whoever can read that file can read the database");
                return Some(master);
            }
            Err(UnlockError::Wrong) => {}
            Err(UnlockError::Other(e)) => {
                tracing::warn!(error = %format!("{e:#}"), "unlocking with CEDAR_UNLOCK_FILE failed; starting locked");
                return None;
            }
        }
    }
    tracing::warn!(file = %path.display(), "what is in CEDAR_UNLOCK_FILE does not unlock; starting locked");
    None
}

#[derive(Clone)]
struct LockedState {
    vault: Vault,
    guard: Arc<Guard>,
    unlocked: Arc<Mutex<Option<MasterKey>>>,
    done: CancellationToken,
}

/// Serve the locked server on `cfg.bind_addr` until someone unlocks it (the master key) or
/// `shutdown` resolves (`None`).
pub async fn serve_locked(
    cfg: &Config,
    vault: Vault,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> Result<Option<MasterKey>> {
    let state = LockedState {
        vault,
        guard: Arc::new(Guard::default()),
        unlocked: Arc::default(),
        done: CancellationToken::new(),
    };
    let keys = AuthKeys::with_roles(&cfg.api_keys, &cfg.admin_keys, &cfg.service_keys);
    let v1 = Router::new()
        .route(
            "/vault",
            get(|| async { Json(json!({ "available": true, "enabled": true, "locked": true, "devices": [] })) }),
        )
        .route("/vault/unlock", post(unlock))
        .fallback(|| async { AppError::Locked })
        .layer(middleware::from_fn_with_state(keys, auth::require_auth));
    let app = Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route(
            "/readyz",
            get(|| async { (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "status": "locked" }))) }),
        )
        .nest("/v1", v1)
        .fallback(|| async { AppError::Locked })
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind(cfg.bind_addr)
        .await
        .with_context(|| format!("binding {}", cfg.bind_addr))?;
    tracing::info!(bind_addr = %cfg.bind_addr, "locked: the database is encrypted; waiting for the password (POST /v1/vault/unlock)");
    let done = state.done.clone();
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            tokio::select! {
                _ = done.cancelled() => {}
                _ = shutdown => {}
            }
        })
        .await?;
    let master = state.unlocked.lock().unwrap().take();
    Ok(master)
}

async fn unlock(State(state): State<LockedState>, body: Body<Proof>) -> Result<(StatusCode, Json<Value>), AppError> {
    let Json(proof) = body?;
    let master = state.guard.unlock(state.vault.clone(), proof.credential()?).await?;
    *state.unlocked.lock().unwrap() = Some(master);
    state.done.cancel();
    tracing::info!("unlocked; starting");
    // The real server takes over the address in a moment; `GET /v1/vault` says when.
    Ok((StatusCode::ACCEPTED, Json(json!({ "enabled": true, "locked": false, "starting": true }))))
}
