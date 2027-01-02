//! The routes of the credentials store, under `/v1`.
//!
//! | Route | Who | What |
//! |---|---|---|
//! | `GET /v1/credentials` | any key | the caller's credentials and the server's, without values |
//! | `POST /v1/credentials` | any key (`"scope": "server"`: admin) | save one |
//! | `GET /v1/credentials/{id}` | its owner (the server's: anyone) | one, without values |
//! | `PATCH /v1/credentials/{id}` | its owner (the server's: admin) | change it |
//! | `DELETE /v1/credentials/{id}` | its owner (the server's: admin) | remove it |
//! | `POST /v1/credentials/{id}/reveal` | its owner, with the password | its values |
//! | `DELETE /v1/credentials/{id}/grants` | its owner | forget every "always allow" given for it |
//! | `GET /v1/credentials/log` | any key | what happened to the caller's credentials |
//! | `GET /v1/credentials/log/verify` | any key | whether the log is whole |
//! | `GET /v1/credentials/sealing-key` | any key | the public key to seal values to before sending them |
//! | `POST /v1/credentials/import` | any key | take in a password manager's export |
//! | `POST /v1/credentials/keys/rotate` | admin | replace the sealing and signing key pairs |

use super::{import, Change, Credential, Kind, NewCredential, PolicyInput, SEAL_INFO, SERVER};
use crate::api::{ApiJson, ApiQuery, AppState};
use crate::auth::{Admin, Owner, Source};
use crate::error::AppError;
use crate::vault::Proof;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use axum::{Extension, Json, Router};
use base64::Engine;
use cedar_vault::pq;
use cedar_vault::zeroize::Zeroizing;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashSet};
use uuid::Uuid;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/credentials", get(list).post(create))
        .route("/credentials/log", get(log))
        .route("/credentials/log/verify", get(verify_log))
        .route("/credentials/sealing-key", get(sealing_key))
        .route("/credentials/import", post(import_export))
        .route("/credentials/keys/rotate", post(rotate_keys))
        .route("/credentials/{id}", get(read).patch(update).delete(remove))
        .route("/credentials/{id}/reveal", post(reveal))
        .route("/credentials/{id}/grants", delete(forget_grants))
}

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

fn server_admin(admin: Admin) -> Result<(), AppError> {
    if admin.0 {
        Ok(())
    } else {
        Err(AppError::Forbidden("the server's credentials are managed by admins (see CEDAR_ADMIN_KEYS)"))
    }
}

/// Values encrypted by the client to the server's sealing key (see [`sealing_key`]), so that
/// they are not readable on the way even where TLS ends before cedar. Inside is a JSON object.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SealedBody {
    key_id: String,
    /// Base64: the encapsulation.
    enc: String,
    /// Base64.
    ciphertext: String,
}

async fn unseal(state: &AppState, sealed: SealedBody) -> Result<Map<String, Value>, AppError> {
    let decode = |text: &str, what: &str| B64.decode(text.trim()).map_err(|_| AppError::BadRequest(format!("sealed.{what} is not base64")));
    let plain = state.credentials.open_sealed(&sealed.key_id, &decode(&sealed.enc, "enc")?, &decode(&sealed.ciphertext, "ciphertext")?).await?;
    let value: Value = serde_json::from_slice(&plain).map_err(|_| AppError::BadRequest("what was sealed is not JSON".into()))?;
    match value {
        Value::Object(map) => Ok(map),
        _ => Err(AppError::BadRequest("what was sealed is not a JSON object".into())),
    }
}

/// The values a request carries: plain in `fields`, or sealed (`{"fields": {...}}` inside).
async fn fields_of(state: &AppState, plain: Option<BTreeMap<String, String>>, sealed: Option<SealedBody>) -> Result<BTreeMap<String, Zeroizing<String>>, AppError> {
    let mut out: BTreeMap<String, Zeroizing<String>> = plain.unwrap_or_default().into_iter().map(|(k, v)| (k, Zeroizing::new(v))).collect();
    if let Some(sealed) = sealed {
        let inner = unseal(state, sealed).await?;
        let Some(fields) = inner.get("fields").and_then(Value::as_object) else {
            return Err(AppError::BadRequest("what was sealed has no fields".into()));
        };
        for (name, value) in fields {
            let Some(text) = value.as_str() else { return Err(AppError::BadRequest(format!("the sealed field {name} is not text"))) };
            out.insert(name.clone(), Zeroizing::new(text.to_string()));
        }
    }
    Ok(out)
}

fn status(state: &AppState) -> Value {
    let kinds: Vec<Value> = [Kind::ApiKey, Kind::Login, Kind::Card, Kind::Bank, Kind::Note]
        .iter()
        .map(|k| json!({ "id": k, "needs_encryption": k.sensitive(), "uses": k.default_uses(), "approval": k.default_approval() }))
        .collect();
    json!({
        "available": state.credentials.available(),
        "encrypted": state.credentials.encrypted(),
        // Whether encryption can be turned on here at all (not with a database in memory).
        "encryption_required": (!state.credentials.encrypted()).then_some(super::ENCRYPTION_REQUIRED),
        "kinds": kinds,
        "sealing": pq::SEAL_ALG,
    })
}

#[derive(Deserialize)]
struct ListQuery {
    /// With an admin key: what cedar keeps for itself (integration keys) too.
    #[serde(default)]
    system: bool,
}

async fn list(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Extension(admin): Extension<Admin>,
    ApiQuery(query): ApiQuery<ListQuery>,
) -> Result<Json<Value>, AppError> {
    let credentials = if state.credentials.available() { state.credentials.list(&owner.0, true, query.system && admin.0).await? } else { Vec::new() };
    let mut out = status(&state);
    out["credentials"] = json!(credentials);
    out["can_manage_server"] = json!(admin.0);
    Ok(Json(out))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateBody {
    kind: Kind,
    name: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    about: Map<String, Value>,
    fields: Option<BTreeMap<String, String>>,
    sealed: Option<SealedBody>,
    #[serde(default)]
    policy: PolicyInput,
    expires_at: Option<i64>,
    /// `server` (admins): every run may use it. Left out: the caller's own.
    scope: Option<String>,
}

fn scope_owner(scope: Option<&str>, owner: &Owner, admin: Admin) -> Result<String, AppError> {
    match scope {
        None | Some("mine") => Ok(owner.0.clone()),
        Some("server") => server_admin(admin).map(|()| SERVER.to_string()),
        Some(_) => Err(AppError::BadRequest("scope is mine or server".into())),
    }
}

async fn create(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Extension(admin): Extension<Admin>,
    ApiJson(body): ApiJson<CreateBody>,
) -> Result<(StatusCode, Json<Credential>), AppError> {
    let for_owner = scope_owner(body.scope.as_deref(), &owner, admin)?;
    let fields = fields_of(&state, body.fields, body.sealed).await?;
    let saved = state
        .credentials
        .create(
            &owner.0,
            NewCredential { owner: for_owner, kind: body.kind, name: body.name, label: body.label, meta: body.about, fields, policy: body.policy, expires_at: body.expires_at },
        )
        .await?;
    Ok((StatusCode::CREATED, Json(saved)))
}

/// The credential `id`, if the caller may see it.
async fn visible(state: &AppState, owner: &Owner, id: &str) -> Result<Credential, AppError> {
    let id = Uuid::parse_str(id).map_err(|_| AppError::NotFound("no such credential"))?;
    state.credentials.get(&owner.0, id).await?.ok_or(AppError::NotFound("no such credential"))
}

/// The credential `id`, if the caller may change it: their own, or the server's for an admin.
async fn editable(state: &AppState, owner: &Owner, admin: Admin, id: &str) -> Result<Credential, AppError> {
    let credential = visible(state, owner, id).await?;
    if credential.owner == SERVER && owner.0 != SERVER {
        server_admin(admin)?;
    }
    Ok(credential)
}

async fn read(State(state): State<AppState>, Extension(owner): Extension<Owner>, Path(id): Path<String>) -> Result<Json<Credential>, AppError> {
    Ok(Json(visible(&state, &owner, &id).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateBody {
    label: Option<String>,
    about: Option<Map<String, Value>>,
    /// Values to set; `""` removes a field.
    fields: Option<BTreeMap<String, String>>,
    sealed: Option<SealedBody>,
    policy: Option<PolicyInput>,
    /// A time in milliseconds, or `null` to remove it.
    #[serde(default, deserialize_with = "present")]
    expires_at: Option<Option<i64>>,
}

/// Tells a field that is `null` from one that is left out.
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<i64>>, D::Error> {
    Option::<i64>::deserialize(d).map(Some)
}

async fn update(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Extension(admin): Extension<Admin>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<UpdateBody>,
) -> Result<Json<Credential>, AppError> {
    let current = editable(&state, &owner, admin, &id).await?;
    let fields = fields_of(&state, body.fields, body.sealed).await?;
    let change = Change { label: body.label, meta: body.about, fields, policy: body.policy, expires_at: body.expires_at };
    Ok(Json(state.credentials.update(&owner.0, &current, change).await?))
}

async fn remove(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Extension(admin): Extension<Admin>,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    let current = editable(&state, &owner, admin, &id).await?;
    state.credentials.delete(&owner.0, &current).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Read a credential's values back. Only for somebody who could unlock Cedar: the password, the
/// recovery key or an enrolled device's key comes with the request. Without encryption there is
/// no such proof, and values are write-only.
async fn reveal(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Extension(admin): Extension<Admin>,
    Extension(source): Extension<Source>,
    Path(id): Path<String>,
    ApiJson(proof): ApiJson<Proof>,
) -> Result<Json<Value>, AppError> {
    let current = editable(&state, &owner, admin, &id).await?;
    if current.slot.is_some() {
        return Err(AppError::Forbidden("what Cedar keeps for an integration is not read back"));
    }
    if !state.vault.enabled() {
        return Err(AppError::EncryptionRequired(
            "Saved values can only be read back while encryption is turned on (Settings → Encryption), with the password that unlocks Cedar. \
             Without it nothing proves that you may read them; save the value again instead."
                .into(),
        ));
    }
    state.vault.prove(&source, proof).await?;
    let values = state.credentials.reveal(&owner.0, &current).await?;
    let fields: Map<String, Value> = values.iter().map(|(k, v)| (k.clone(), json!(v.as_str()))).collect();
    Ok(Json(json!({ "id": current.id, "name": current.name, "fields": fields })))
}

async fn forget_grants(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Extension(admin): Extension<Admin>,
    Path(id): Path<String>,
) -> Result<StatusCode, AppError> {
    let current = editable(&state, &owner, admin, &id).await?;
    state.credentials.forget_grants(&current).await?;
    state.credentials.log(super::audit::Entry::new(&current, "revoked").actor(&owner.0)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct LogQuery {
    credential: Option<Uuid>,
    before: Option<i64>,
    limit: Option<i64>,
    /// `server`: the log of the server's credentials.
    scope: Option<String>,
}

async fn log(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Extension(admin): Extension<Admin>,
    ApiQuery(query): ApiQuery<LogQuery>,
) -> Result<Json<Value>, AppError> {
    let whose = if query.scope.as_deref() == Some("server") {
        server_admin(admin)?;
        SERVER
    } else {
        owner.0.as_str()
    };
    let entries = state.credentials.audit().list(whose, query.credential, query.before, query.limit.unwrap_or(50)).await?;
    let next_before = entries.last().map(|e| e.seq);
    Ok(Json(json!({ "entries": entries, "next_before": next_before })))
}

async fn verify_log(State(state): State<AppState>) -> Result<Json<Value>, AppError> {
    // Sign what is not signed yet, so the answer covers the whole log.
    state.credentials.checkpoint().await?;
    Ok(Json(json!(state.credentials.verify_log().await?)))
}

async fn sealing_key(State(state): State<AppState>) -> Result<Json<Value>, AppError> {
    let (key_id, public) = state.credentials.sealing_key().await?;
    Ok(Json(json!({
        "alg": pq::SEAL_ALG,
        "kem": "X-Wing (ML-KEM-768 + X25519)", "kdf": "HKDF-SHA256", "aead": "AES-256-GCM",
        "key_id": key_id,
        "public_key": B64.encode(&public),
        // HPKE's info; the additional data of the one message is the key id.
        "info": String::from_utf8_lossy(SEAL_INFO),
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportBody {
    /// `bitwarden`, `1password` or `csv`.
    format: String,
    /// The export's text, or sealed (`{"data": "..."}` inside).
    data: Option<String>,
    sealed: Option<SealedBody>,
    scope: Option<String>,
}

async fn import_export(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Extension(admin): Extension<Admin>,
    ApiJson(body): ApiJson<ImportBody>,
) -> Result<Json<Value>, AppError> {
    let for_owner = scope_owner(body.scope.as_deref(), &owner, admin)?;
    if !state.credentials.encrypted() {
        return Err(AppError::EncryptionRequired(super::ENCRYPTION_REQUIRED.into()));
    }
    let data = match (body.data, body.sealed) {
        (Some(data), None) => Zeroizing::new(data),
        (None, Some(sealed)) => {
            let inner = unseal(&state, sealed).await?;
            Zeroizing::new(inner.get("data").and_then(Value::as_str).ok_or_else(|| AppError::BadRequest("what was sealed has no data".into()))?.to_string())
        }
        _ => return Err(AppError::BadRequest("give the export as data, or sealed".into())),
    };
    let entries = import::parse(&body.format, &data)?;
    let mut taken: HashSet<String> = state.credentials.list(&for_owner, false, false).await?.into_iter().map(|c| c.name).collect();
    let (new, mut skipped) = import::credentials(&for_owner, entries, &mut taken);
    let mut imported = Vec::new();
    for credential in new {
        let title = credential.label.clone();
        match state.credentials.create(&owner.0, credential).await {
            Ok(saved) => imported.push(saved),
            Err(AppError::Internal(e)) => return Err(AppError::Internal(e)),
            Err(e) => skipped.push(import::Skipped { title, reason: e.to_string() }),
        }
    }
    state
        .credentials
        .log(super::audit::Entry::server("import", "imported").owner(&for_owner).actor(&owner.0).detail(json!({ "format": body.format, "imported": imported.len(), "skipped": skipped.len() })))
        .await?;
    Ok(Json(json!({ "imported": imported, "skipped": skipped })))
}

async fn rotate_keys(State(state): State<AppState>, Extension(owner): Extension<Owner>, Extension(admin): Extension<Admin>) -> Result<Json<Value>, AppError> {
    server_admin(admin)?;
    Ok(Json(state.credentials.rotate_keypairs(&owner.0).await?))
}
