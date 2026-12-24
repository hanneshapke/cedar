//! Encryption at rest for the chat's own database, and the lock screen's server side.
//!
//! The key file is cedar's (`cedar::vault`). This server keeps none: its database is encrypted
//! under a key that only an unlocked cedar hands out, so it is locked exactly when cedar is.
//!
//! * At start it asks cedar. Encryption off: the database is opened as it is. On and unlocked:
//!   it gets the key (and encrypts the database first if it was plain). Locked: it serves the
//!   pages, says so (`"locked": true` in `/api/config`), passes an unlock on to cedar
//!   (`POST /api/unlock`) and refuses the rest with `423` until cedar is open.
//! * While running it follows cedar ([`watch`]): when cedar locks, or encryption is turned on or
//!   off there, this server restarts itself into the matching state. That encryption is off it
//!   believes only with a proof made with its key ([`DbKey::off_proof`]): an empty cedar, or
//!   something else at its address, must not get this database decrypted.
//! * Cedar's key file notes when this database is encrypted ([`note_encrypted`]). A plain one is
//!   refused from then on, since somebody put it there.
//! * `/api/vault` and its neighbours are cedar's `/v1/vault` routes for the settings page, plus
//!   what this server has to do around them (unlock cedar again after turning encryption on,
//!   decrypt its own database before cedar forgets the key).

use crate::api::{self, AppState, Scoped};
use crate::cedar::CedarClient;
use crate::config::Config;
use crate::error::AppError;
use anyhow::{bail, Context, Result};
use axum::extract::rejection::JsonRejection;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use cedar_vault::db::{self, DbState};
use cedar_vault::DbKey;
use reqwest::Method;
use serde_json::{json, Value};
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// How often cedar is asked whether it is still unlocked.
const WATCH_EVERY: Duration = Duration::from_secs(5);
/// How long cedar gets to come back after it restarts itself (it encrypts or decrypts its
/// database on the way, which takes a while for a large one).
const CEDAR_RESTART: Duration = Duration::from_secs(180);
const POLL: Duration = Duration::from_millis(250);

/// What to do once this server has shut down, before it starts afresh.
enum After {
    /// Decrypt this database; then, with a proof (the password), have cedar turn encryption off.
    /// Without one cedar already has, and this is catching up while the key is still in memory.
    Decrypt { then_disable: Option<Value> },
}

/// This database's key as cedar hands it out.
#[derive(Clone)]
pub struct ChatKey {
    pub key: DbKey,
    /// Those from before cedar's master key was rotated, until this database is known to have moved.
    pub previous: Vec<DbKey>,
    /// The database may still be plain, and is then to be encrypted: encryption is being turned on
    /// or off (see `cedar_vault::Vault::may_be_plain`).
    pub may_be_plain: bool,
}

/// Have cedar note that this database is encrypted, once it is open under `key`; it then forgets
/// the keys from before a rotation.
pub async fn note_encrypted(cedar: &CedarClient, key: Option<&ChatKey>) {
    let Some(key) = key.filter(|k| k.may_be_plain || !k.previous.is_empty()) else { return };
    match cedar.vault_call(Method::PUT, "/keys/chat", Some(&json!({ "encrypted": true, "key_id": key.key.id() }))).await {
        Ok(_) => {}
        Err(e) if too_old(&e) => {}
        Err(e) => tracing::warn!(error = %e, "could not tell cedar that this database is encrypted; tried again at the next start"),
    }
}

/// A cedar from before `PUT /v1/vault/keys/chat`.
fn too_old(e: &AppError) -> bool {
    matches!(e, AppError::Upstream { status: StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED, .. })
}

/// Whether `status`, which says that encryption is off, comes from the cedar that `key` is from.
fn off_is_proven(key: &DbKey, status: &Value) -> bool {
    status["chat_off_proofs"].as_array().is_some_and(|proofs| proofs.iter().filter_map(Value::as_str).any(|proof| key.is_off_proof(proof)))
}

/// Whether cedar has rotated its master key since this server got `key`. Only if it says that
/// `key` is an earlier one of its own: another cedar's key would not open this database, and
/// restarting for it would forget the one that does.
async fn rotated(cedar: &CedarClient, key: &DbKey, status: &Value) -> bool {
    if !unlocked(status) || status["chat_key_id"].as_str().is_none_or(|id| id == key.id()) {
        return false;
    }
    cedar.vault_chat_key().await.is_ok_and(|now| now.previous.iter().any(|k| k.id() == key.id()))
}

/// This database's key while it is open, and the switch that restarts the server.
pub struct VaultLink {
    key: Option<DbKey>,
    db_path: Option<PathBuf>,
    restart: CancellationToken,
    after: Mutex<Option<After>>,
    /// A change this server is carrying out with cedar is under way, during which cedar's state
    /// is expected to move: [`watch`] keeps out of it.
    busy: AtomicBool,
}

impl VaultLink {
    pub fn off() -> Self {
        Self::new(None, None)
    }

    pub fn new(key: Option<DbKey>, db_path: Option<PathBuf>) -> Self {
        Self { key, db_path, restart: CancellationToken::new(), after: Mutex::new(None), busy: AtomicBool::new(false) }
    }

    pub async fn restart_requested(&self) {
        self.restart.cancelled().await
    }

    pub fn restarting(&self) -> bool {
        self.restart.is_cancelled()
    }

    /// The last step before the restart, with the database closed.
    pub async fn before_restart(&self, cedar: &CedarClient) -> Result<()> {
        let Some(After::Decrypt { then_disable }) = self.after.lock().unwrap().take() else {
            return Ok(());
        };
        if let (Some(key), Some(path)) = (&self.key, &self.db_path) {
            if db::db_state(path)? == DbState::Encrypted {
                tracing::info!(database = %path.display(), "decrypting the database");
                db::decrypt_file(path, key).await?;
            }
        }
        if let Some(proof) = then_disable {
            // This database is plain now, so cedar may forget the key.
            cedar.vault_call(Method::DELETE, "", Some(&proof)).await.map_err(|e| anyhow::anyhow!("cedar did not turn encryption off: {e}"))?;
            // Not before cedar says it is off: started sooner, this server would find it still
            // on, encrypt its database again, and lose the key a moment later.
            if !wait_for(cedar, CEDAR_RESTART, |s| s["enabled"] == false).await {
                tracing::warn!("cedar has not finished turning encryption off; this database is encrypted again if it never does");
            }
        }
        Ok(())
    }
}

async fn wait_for(cedar: &CedarClient, within: Duration, want: impl Fn(&Value) -> bool) -> bool {
    let deadline = Instant::now() + within;
    loop {
        if let Ok(Some(status)) = cedar.vault_status().await {
            if want(&status) {
                return true;
            }
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(POLL).await;
    }
}

fn unlocked(status: &Value) -> bool {
    status["enabled"] == true && status["locked"] == false
}

// -- start ----------------------------------------------------------------------------------

/// How the database is to be opened.
pub enum Start {
    /// With this key, or plain.
    Open(Option<ChatKey>),
    /// The server was stopped while it was locked.
    Stop,
}

/// Work out how to open the database from what cedar says, serving locked on `cfg.bind_addr`
/// for as long as cedar is.
pub async fn start(cfg: &Config, cedar: &CedarClient, shutdown: impl std::future::Future<Output = ()> + Send + 'static) -> Result<Start> {
    let Some(path) = db::db_path(&cfg.database_url)? else {
        return Ok(Start::Open(None));
    };
    // Before it waits locked: a crash while encryption was being turned off left it in plain text.
    match db::remove_unfinished_copy(&path) {
        Ok(false) => {}
        Ok(true) => tracing::warn!("removed an unfinished copy of the database that a crash left behind"),
        Err(e) => tracing::error!(error = %format!("{e:#}"), "an unfinished copy of the database is still there; remove it by hand"),
    }
    let encrypted = db::db_state(&path)? == DbState::Encrypted;
    match cedar.vault_status().await {
        Ok(Some(status)) if unlocked(&status) => return Ok(Start::Open(Some(chat_key(cedar).await?))),
        Ok(Some(status)) if status["locked"] == true => {}
        Ok(_) if encrypted => bail!(
            "{} is encrypted, but cedar at {} has encryption turned off, so there is no key for it. \
             Is CEDAR_URL the cedar this database was used with?",
            path.display(),
            cfg.cedar_url
        ),
        Ok(_) => return Ok(Start::Open(None)),
        // Not there yet. An encrypted database waits for it behind the lock screen; a plain one
        // is opened as before, and `watch` restarts this server if cedar turns out to encrypt.
        Err(e) if encrypted => tracing::warn!(error = %e, "cedar can't be reached; staying locked until it can"),
        Err(e) => {
            tracing::warn!(error = %e, "cedar can't be reached; opening the database as it is");
            return Ok(Start::Open(None));
        }
    }
    Ok(match serve_locked(cfg, cedar.clone(), shutdown).await? {
        Some(key) => Start::Open(Some(key)),
        None => Start::Stop,
    })
}

async fn chat_key(cedar: &CedarClient) -> Result<ChatKey> {
    cedar.vault_chat_key().await.map_err(|e| match e {
        AppError::Upstream { status: StatusCode::FORBIDDEN, .. } => anyhow::anyhow!(
            "cedar's database is encrypted, and CEDAR_API_KEY may not have the key for this one: \
             add it to cedar's CEDAR_ADMIN_KEYS or CEDAR_SERVICE_KEYS"
        ),
        e => anyhow::anyhow!("getting this database's key from cedar: {e}"),
    })
}

// -- locked ---------------------------------------------------------------------------------

#[derive(Clone)]
struct Locked {
    cfg: Arc<Config>,
    cedar: CedarClient,
    key: Arc<Mutex<Option<ChatKey>>>,
    done: CancellationToken,
}

impl Locked {
    /// Cedar is open: take the key and let the real server start.
    async fn finish(&self) -> Result<(), AppError> {
        let key = self.cedar.vault_chat_key().await?;
        *self.key.lock().unwrap() = Some(key);
        self.done.cancel();
        Ok(())
    }
}

/// The locked server: the pages (so the lock screen shows), `/api/config`, `/api/vault`,
/// `/api/unlock`, and `423` for the rest of `/api`. These need no access token: users' tokens
/// are in the database that is locked, and the password is what counts here (cedar slows
/// guessing it). Returns this database's key once cedar is unlocked, from here or anywhere.
async fn serve_locked(cfg: &Config, cedar: CedarClient, shutdown: impl std::future::Future<Output = ()> + Send + 'static) -> Result<Option<ChatKey>> {
    let state = Locked { cfg: Arc::new(cfg.clone()), cedar, key: Arc::default(), done: CancellationToken::new() };
    let api = Router::new()
        .route("/config", get(|State(s): State<Locked>| async move { Json(api::config_json(&s.cfg, true)) }))
        .route("/vault", get(|| async { Json(json!({ "available": true, "enabled": true, "locked": true, "changing": false, "manage": false, "devices": [] })) }))
        .route("/unlock", post(unlock))
        .fallback(|| async { AppError::Locked });
    let app = api::pages::<Locked>()
        .nest("/api", api)
        .fallback(|| async { AppError::NotFound("no such route") })
        .layer(DefaultBodyLimit::max(64 * 1024))
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind(cfg.bind_addr).await.with_context(|| format!("binding {}", cfg.bind_addr))?;
    tracing::info!("locked: open http://{} and enter the password", cfg.bind_addr);

    // Unlocked some other way (cedar's own API, its CEDAR_UNLOCK_FILE after a restart).
    let follower = state.clone();
    let follow = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = follower.done.cancelled() => return,
                _ = tokio::time::sleep(Duration::from_secs(2)) => {}
            }
            if matches!(follower.cedar.vault_status().await, Ok(Some(s)) if unlocked(&s)) && follower.finish().await.is_ok() {
                return;
            }
        }
    });
    let done = state.done.clone();
    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(async move {
            tokio::select! {
                _ = done.cancelled() => {}
                _ = shutdown => {}
            }
        })
        .await?;
    follow.abort();
    let key = state.key.lock().unwrap().take();
    Ok(key)
}

type Body = Result<Json<Value>, JsonRejection>;

/// Who an attempt on the locked server comes from: the address, for IPv6 its /64, which is what one
/// customer has. Behind a proxy on this computer (`tailscale serve`, nginx) that is the last
/// address in `X-Forwarded-For`, which the proxy put there; those before it anyone can send.
fn source(peer: IpAddr, headers: &HeaderMap) -> String {
    let forwarded = headers.get_all("x-forwarded-for").iter().next_back().and_then(|v| v.to_str().ok()?.rsplit(',').next()?.trim().parse().ok());
    let address = if peer.to_canonical().is_loopback() { forwarded.unwrap_or(peer) } else { peer };
    match address.to_canonical() {
        IpAddr::V4(v4) => format!("address {v4}"),
        IpAddr::V6(v6) => format!("address {}/64", Ipv6Addr::from_bits(v6.to_bits() >> 64 << 64)),
    }
}

async fn unlock(
    State(state): State<Locked>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Body,
) -> Result<(StatusCode, Json<Value>), AppError> {
    let Json(proof) = body?;
    state.cedar.vault_call_from(&source(peer.ip(), &headers), Method::POST, "/unlock", Some(&proof)).await?;
    // Cedar starts for real now (and encrypts its database, the first time).
    if !wait_for(&state.cedar, CEDAR_RESTART, unlocked).await {
        return Err(AppError::BadGateway("cedar took the password but has not started yet; try again in a moment".into()));
    }
    state.finish().await?;
    tracing::info!("unlocked; starting");
    Ok((StatusCode::ACCEPTED, Json(json!({ "enabled": true, "locked": false, "starting": true }))))
}

// -- running --------------------------------------------------------------------------------

/// Follow cedar: restart this server when cedar is locked, or when encryption was turned on or
/// off there without this server's doing.
pub fn watch(state: AppState, stop: CancellationToken) -> JoinHandle<()> {
    tokio::spawn(async move {
        let vault = state.vault.clone();
        if vault.db_path.is_none() {
            return;
        }
        let mut told = false;
        loop {
            tokio::select! {
                _ = stop.cancelled() => return,
                _ = tokio::time::sleep(WATCH_EVERY) => {}
            }
            if vault.busy.load(Ordering::SeqCst) || vault.restarting() {
                continue;
            }
            let Ok(Some(status)) = state.cedar.vault_status().await else { continue };
            // Asked again after the await: a change may have started meanwhile.
            if vault.busy.load(Ordering::SeqCst) {
                continue;
            }
            let reason = if status["locked"] == true {
                "cedar is locked"
            } else if status["enabled"] == true && vault.key.is_none() {
                "cedar encrypts now; encrypting this database too"
            } else if matches!(&vault.key, Some(key) if rotated(&state.cedar, key, &status).await) {
                "cedar has a new master key; moving this database to it"
            } else if let (Some(key), true) = (&vault.key, status["enabled"] == false) {
                if !off_is_proven(key, &status) {
                    // Not locked either: this process may be the last to have the key.
                    if !std::mem::replace(&mut told, true) {
                        tracing::error!(
                            "cedar says that encryption is off, but does not prove it is the cedar this database was encrypted with; \
                             the database stays encrypted. Check CEDAR_URL and cedar's DATABASE_URL. If that cedar is gone for good, \
                             do not stop this server, which has the only key left: turn encryption off in Settings (DELETE /api/vault) first"
                        );
                    }
                    continue;
                }
                // The key is gone from cedar and only in this process: use it while it is here.
                *vault.after.lock().unwrap() = Some(After::Decrypt { then_disable: None });
                "cedar no longer encrypts; decrypting this database too"
            } else {
                continue;
            };
            tracing::info!("{reason}: restarting");
            vault.restart.cancel();
            return;
        }
    })
}

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/vault", get(status).post(enable).delete(disable))
        .route("/unlock", post(check))
        .route("/lock", post(lock))
        .route("/vault/password", put(set_password))
        .route("/vault/rotate", post(rotate))
        .route("/vault/devices", post(add_device))
        .route("/vault/devices/{id}", delete(remove_device))
}

/// Cedar's answer, plus whether this caller may change anything (`manage`), and whether a change
/// is still on its way through the two servers (`changing`): this one restarts once more before
/// it has caught up with cedar, so a page waits for `changing` to be false.
async fn status(Scoped(state): Scoped, headers: HeaderMap) -> Result<Json<Value>, AppError> {
    let mut status = state.cedar.vault_status().await?.unwrap_or_else(|| json!({ "available": false, "enabled": false, "locked": false, "devices": [] }));
    let vault = &state.vault;
    if let (Some(key), true) = (&vault.key, status["enabled"] == false) {
        if !off_is_proven(key, &status) {
            // Cedar can't speak for this database, which is encrypted (see `watch`).
            status["available"] = json!(true);
            status["enabled"] = json!(true);
        }
    }
    if let Some(fields) = status.as_object_mut() {
        fields.remove("chat_off_proofs");
        fields.remove("chat_key_id");
    }
    let behind = vault.db_path.is_some() && status["locked"] == false && (status["enabled"] == true) != vault.key.is_some();
    status["changing"] = json!(behind || vault.busy.load(Ordering::SeqCst) || vault.restarting());
    status["manage"] = json!(api::require_owner(&state, &headers).is_ok());
    Ok(Json(status))
}

/// Turn encryption on. Cedar makes the key file and restarts locked; this server then unlocks it
/// with the password it was just given, and restarts itself to encrypt its own database. The
/// answer has the recovery key, shown once; `GET /api/vault` says when everything is back.
async fn enable(Scoped(state): Scoped, headers: HeaderMap, body: Body) -> Result<(StatusCode, Json<Value>), AppError> {
    api::require_owner(&state, &headers)?;
    let Json(body) = body?;
    let password = body["password"].as_str().unwrap_or_default().to_string();
    let answer = restart_cedar(&state, "", &json!({ "password": password }), password.clone()).await?;
    Ok((StatusCode::ACCEPTED, Json(answer)))
}

/// Replace cedar's master key, and with it this database's: what [`enable`] does, for keys that
/// are there already. The answer has the new recovery key.
async fn rotate(Scoped(state): Scoped, headers: HeaderMap, body: Body) -> Result<(StatusCode, Json<Value>), AppError> {
    api::require_owner(&state, &headers)?;
    let Json(body) = body?;
    let password = body["new_password"].as_str().or(body["password"].as_str()).unwrap_or_default().to_string();
    let answer = restart_cedar(&state, "/rotate", &body, password).await?;
    Ok((StatusCode::ACCEPTED, Json(answer)))
}

/// `POST` to the vault route `path`, after which cedar restarts locked; then, in the background,
/// unlock it with `password` and restart this server too. Cedar's answer.
async fn restart_cedar(state: &AppState, path: &str, body: &Value, password: String) -> Result<Value, AppError> {
    let vault = state.vault.clone();
    if vault.busy.swap(true, Ordering::SeqCst) {
        return Err(AppError::Conflict("a change to the encryption is already under way".into()));
    }
    let answer = match state.cedar.vault_call(Method::POST, path, Some(body)).await {
        Ok(answer) => answer,
        Err(e) => {
            vault.busy.store(false, Ordering::SeqCst);
            return Err(e);
        }
    };
    let cedar = state.cedar.clone();
    tokio::spawn(async move {
        let proof = json!({ "password": password });
        let opened = wait_for(&cedar, CEDAR_RESTART, |s| s["locked"] == true).await
            && cedar.vault_call(Method::POST, "/unlock", Some(&proof)).await.is_ok()
            && wait_for(&cedar, CEDAR_RESTART, unlocked).await;
        if !opened {
            tracing::warn!("cedar is encrypted but could not be unlocked again from here; unlock it on the lock screen");
        }
        // Either way this server restarts: to encrypt its database, or to show the lock screen.
        vault.restart.cancel();
    });
    Ok(answer)
}

/// On a running server everything is unlocked already; this says whether a password or key is
/// right (the apps check one before they keep it).
async fn check(Scoped(state): Scoped, body: Body) -> Result<Json<Value>, AppError> {
    let Json(proof) = body?;
    Ok(Json(state.cedar.vault_call(Method::POST, "/unlock", Some(&proof)).await?))
}

async fn lock(Scoped(state): Scoped, headers: HeaderMap) -> Result<(StatusCode, Json<Value>), AppError> {
    api::require_owner(&state, &headers)?;
    let vault = state.vault.clone();
    if vault.busy.swap(true, Ordering::SeqCst) {
        return Err(AppError::Conflict("a change to the encryption is already under way".into()));
    }
    if let Err(e) = state.cedar.vault_call(Method::POST, "/lock", None).await {
        vault.busy.store(false, Ordering::SeqCst);
        return Err(e);
    }
    let cedar = state.cedar.clone();
    tokio::spawn(async move {
        // Once cedar says so, or this server would start again unlocked for a moment.
        wait_for(&cedar, Duration::from_secs(30), |s| s["locked"] == true).await;
        vault.restart.cancel();
    });
    Ok((StatusCode::ACCEPTED, Json(json!({ "enabled": true, "locked": true }))))
}

async fn set_password(Scoped(state): Scoped, headers: HeaderMap, body: Body) -> Result<Json<Value>, AppError> {
    api::require_owner(&state, &headers)?;
    let Json(body) = body?;
    Ok(Json(state.cedar.vault_call(Method::PUT, "/password", Some(&body)).await?))
}

/// Any signed-in user's device may enroll: the password it has to send is what counts.
async fn add_device(Scoped(state): Scoped, body: Body) -> Result<Json<Value>, AppError> {
    let Json(body) = body?;
    Ok(Json(state.cedar.vault_call(Method::POST, "/devices", Some(&body)).await?))
}

/// Remove an enrolled device: the owner may remove any, and a device itself, by sending its own
/// `{"device_secret"}` (the phone apps, when someone turns Face ID unlock off there).
async fn remove_device(Scoped(state): Scoped, headers: HeaderMap, Path(id): Path<String>, body: axum::body::Bytes) -> Result<StatusCode, AppError> {
    if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(AppError::NotFound("no such device"));
    }
    let secret = serde_json::from_slice::<Value>(&body).ok().and_then(|b| b["device_secret"].as_str().map(str::to_owned));
    match secret {
        // cedar checks the secret as it would for an unlock (and slows guessing the same way).
        Some(secret) => {
            state.cedar.vault_call(Method::POST, "/unlock", Some(&json!({ "device_id": id, "device_secret": secret }))).await?;
        }
        None => api::require_owner(&state, &headers)?,
    }
    state.cedar.vault_call(Method::DELETE, &format!("/devices/{id}"), None).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Turn encryption off. The password is checked first; then this server stops, decrypts its own
/// database, and only then has cedar do the same and drop the key file ([`VaultLink::before_restart`]).
async fn disable(Scoped(state): Scoped, headers: HeaderMap, body: Body) -> Result<(StatusCode, Json<Value>), AppError> {
    api::require_owner(&state, &headers)?;
    let Json(proof) = body?;
    // Cedar refuses a device here too, but only once this database is decrypted already.
    if !proof["device_id"].is_null() || !proof["device_secret"].is_null() {
        return Err(AppError::BadRequest("a device can only unlock; give the password or the recovery key".into()));
    }
    let checked = state.cedar.vault_call(Method::POST, "/unlock", Some(&proof)).await?;
    let vault = &state.vault;
    // Cedar has no encryption, and this database does: only its owner can say that this is meant.
    let alone = checked["enabled"] != true;
    if alone && vault.key.is_none() {
        return Err(AppError::Conflict("encryption is not turned on".into()));
    }
    if vault.busy.swap(true, Ordering::SeqCst) {
        return Err(AppError::Conflict("a change to the encryption is already under way".into()));
    }
    if !alone {
        // Should cedar then fail to turn it off, this database is plain and may be encrypted again.
        let mut note = proof.clone();
        note["encrypted"] = json!(false);
        match state.cedar.vault_call(Method::PUT, "/keys/chat", Some(&note)).await {
            Err(e) if !too_old(&e) => {
                vault.busy.store(false, Ordering::SeqCst);
                return Err(e);
            }
            _ => {}
        }
    }
    *vault.after.lock().unwrap() = Some(After::Decrypt { then_disable: (!alone).then_some(proof) });
    vault.restart.cancel();
    Ok((StatusCode::ACCEPTED, Json(json!({ "enabled": false, "locked": false }))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attempts_count_for_the_address_they_come_from() {
        let from = |peer: &str, forwarded: &[&str]| {
            let mut headers = HeaderMap::new();
            for value in forwarded {
                headers.append("x-forwarded-for", value.parse().unwrap());
            }
            source(peer.parse().unwrap(), &headers)
        };
        assert_eq!(from("192.0.2.1", &[]), "address 192.0.2.1");
        assert_eq!(from("::ffff:192.0.2.1", &[]), "address 192.0.2.1");
        assert_eq!(from("2001:db8:1:2:3:4:5:6", &[]), "address 2001:db8:1:2::/64");
        // Only a proxy on this computer is believed, and only what it added itself.
        assert_eq!(from("192.0.2.1", &["198.51.100.7"]), "address 192.0.2.1");
        assert_eq!(from("127.0.0.1", &["203.0.113.9, 198.51.100.7"]), "address 198.51.100.7");
        assert_eq!(from("::1", &["203.0.113.9", "198.51.100.7"]), "address 198.51.100.7");
        assert_eq!(from("127.0.0.1", &["nonsense"]), "address 127.0.0.1");
    }
}
