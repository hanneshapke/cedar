//! Text to speech over HTTP: where the agent has text read aloud, and choosing it. cedar does all
//! of it (its `src/media/tts`): it holds the provider's address and key and runs the model for this
//! computer. These routes pass the Settings page's requests on; the key goes from the browser to
//! this server to cedar, is stored there, and comes back in no answer.

use super::{require_models_access, ApiJson, Scoped};
use crate::error::AppError;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde_json::Value;

/// Where text is read aloud, if anywhere. Anyone who may chat may ask.
pub async fn get(Scoped(state): Scoped) -> Result<Json<Value>, AppError> {
    Ok(Json(state.cedar.tts().await?))
}

/// Chooses where text is read aloud: `{"mode": "off" | "local" | "remote", "voice"?, "base_url"?,
/// "model"?, "api_key"?}`. For whoever may manage the models: it decides what the server runs and
/// which provider the texts are sent to.
pub async fn put(Scoped(state): Scoped, headers: HeaderMap, ApiJson(body): ApiJson<Value>) -> Result<(StatusCode, Json<Value>), AppError> {
    require_models_access(&state, &headers)?;
    if !body["mode"].is_string() {
        return Err(AppError::BadRequest("mode is missing: off, local or remote".into()));
    }
    let (code, status) = state.cedar.set_tts(&body).await?;
    Ok((code, Json(status)))
}

/// Deletes the text-to-speech model that was downloaded for this computer.
pub async fn remove_local(Scoped(state): Scoped, headers: HeaderMap) -> Result<Json<Value>, AppError> {
    require_models_access(&state, &headers)?;
    Ok(Json(state.cedar.remove_local_tts().await?))
}
