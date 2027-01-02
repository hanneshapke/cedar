//! Saved credentials (`/api/credentials`): the API keys, logins and cards the person keeps for
//! Cedar to use. cedar keeps and encrypts them (see `credentials` in cedar's README); this service
//! passes the requests on for whoever is signed in. A value the page sealed to cedar's key passes
//! through here unread. cedar gives a value back only for what unlocks it (`reveal`).
//!
//! The server's own set (`scope: server`) is for every user's runs, so only whoever runs this
//! server changes it: the admin token where there is one, otherwise the primary user.

use super::*;

/// An export from a password manager can be large.
pub(super) const MAX_IMPORT_BODY_BYTES: usize = 8 << 20;

fn credential_id(raw: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(raw).map_err(|_| AppError::NotFound("credential not found"))
}

fn server_scope(value: &Value) -> bool {
    value["scope"] == "server"
}

/// `GET /api/credentials`: the person's credentials and the server's, without values, with what
/// this server can keep. A cedar from before credentials answers `{"supported": false}`.
pub(super) async fn list(Scoped(state): Scoped, headers: HeaderMap) -> Result<Json<Value>, AppError> {
    let mut body = match state.cedar.credentials_call(reqwest::Method::GET, "", None).await {
        Err(AppError::Upstream { status: StatusCode::NOT_FOUND, .. }) => return Ok(Json(json!({ "supported": false, "credentials": [] }))),
        other => other?,
    };
    body["supported"] = json!(true);
    // cedar says what this service's key may do; who of its users may is decided here.
    let may = body["can_manage_server"].as_bool().unwrap_or(false) && require_owner(&state, &headers).is_ok();
    body["can_manage_server"] = json!(may);
    Ok(Json(body))
}

/// `POST /api/credentials`: save one. Its values come plain or sealed (`sealed`).
pub(super) async fn create(Scoped(state): Scoped, headers: HeaderMap, ApiJson(body): ApiJson<Value>) -> Result<(StatusCode, Json<Value>), AppError> {
    if server_scope(&body) {
        require_owner(&state, &headers)?;
    }
    let saved = state.cedar.credentials_call(reqwest::Method::POST, "", Some(&body)).await?;
    Ok((StatusCode::CREATED, Json(saved)))
}

/// The credential, after checking that this user may change it.
async fn editable(state: &AppState, headers: &HeaderMap, id: &str) -> Result<Uuid, AppError> {
    let id = credential_id(id)?;
    let current = state.cedar.credentials_call(reqwest::Method::GET, &format!("/{id}"), None).await?;
    if server_scope(&current) {
        require_owner(state, headers)?;
    }
    Ok(id)
}

/// `PATCH /api/credentials/{id}`: change what is noted about one, its values or where it may be used.
pub(super) async fn update(Scoped(state): Scoped, headers: HeaderMap, Path(id): Path<String>, ApiJson(body): ApiJson<Value>) -> Result<Json<Value>, AppError> {
    let id = editable(&state, &headers, &id).await?;
    Ok(Json(state.cedar.credentials_call(reqwest::Method::PATCH, &format!("/{id}"), Some(&body)).await?))
}

/// `DELETE /api/credentials/{id}`: delete one, its values and what was allowed for it.
pub(super) async fn delete(Scoped(state): Scoped, headers: HeaderMap, Path(id): Path<String>) -> Result<StatusCode, AppError> {
    let id = editable(&state, &headers, &id).await?;
    state.cedar.credentials_call(reqwest::Method::DELETE, &format!("/{id}"), None).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/credentials/{id}/reveal`: one's values, for the password that unlocks Cedar, the
/// recovery key or an enrolled device's secret. cedar checks it, counts wrong ones and notes it
/// in the log; the answer is kept nowhere on the way.
pub(super) async fn reveal(Scoped(state): Scoped, headers: HeaderMap, Path(id): Path<String>, ApiJson(proof): ApiJson<Value>) -> Result<Response, AppError> {
    let id = editable(&state, &headers, &id).await?;
    let values = state.cedar.reveal_credential(id, &proof).await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(values)).into_response())
}

/// `DELETE /api/credentials/{id}/grants`: take back every "always allow", so Cedar asks again.
pub(super) async fn forget_grants(Scoped(state): Scoped, headers: HeaderMap, Path(id): Path<String>) -> Result<StatusCode, AppError> {
    let id = editable(&state, &headers, &id).await?;
    state.cedar.credentials_call(reqwest::Method::DELETE, &format!("/{id}/grants"), None).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub(super) struct LogQuery {
    credential: Option<Uuid>,
    before: Option<i64>,
    scope: Option<String>,
}

/// `GET /api/credentials/log`: when each was saved, changed, used and refused, newest first.
pub(super) async fn log(Scoped(state): Scoped, headers: HeaderMap, Query(query): Query<LogQuery>) -> Result<Json<Value>, AppError> {
    let mut path = "/log?limit=50".to_string();
    if let Some(id) = query.credential {
        path.push_str(&format!("&credential={id}"));
    }
    if let Some(before) = query.before {
        path.push_str(&format!("&before={before}"));
    }
    if query.scope.as_deref() == Some("server") {
        require_owner(&state, &headers)?;
        path.push_str("&scope=server");
    }
    Ok(Json(state.cedar.credentials_call(reqwest::Method::GET, &path, None).await?))
}

/// `GET /api/credentials/log/verify`: whether the log is whole and signed by this server.
pub(super) async fn verify_log(Scoped(state): Scoped) -> Result<Json<Value>, AppError> {
    Ok(Json(state.cedar.credentials_call(reqwest::Method::GET, "/log/verify", None).await?))
}

/// `GET /api/credentials/sealing-key`: the key the page seals values to before it sends them.
pub(super) async fn sealing_key(Scoped(state): Scoped) -> Result<Json<Value>, AppError> {
    Ok(Json(state.cedar.credentials_call(reqwest::Method::GET, "/sealing-key", None).await?))
}

/// `POST /api/credentials/import`: an export from a password manager, plain or sealed.
pub(super) async fn import(Scoped(state): Scoped, headers: HeaderMap, ApiJson(body): ApiJson<Value>) -> Result<Json<Value>, AppError> {
    if server_scope(&body) {
        require_owner(&state, &headers)?;
    }
    Ok(Json(state.cedar.credentials_call(reqwest::Method::POST, "/import", Some(&body)).await?))
}
