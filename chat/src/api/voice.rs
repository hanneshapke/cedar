//! Voice input over HTTP: where recordings are written down, choosing it, and writing a
//! recording down. cedar does all of it (its `src/media/speech`), since the agent's
//! `transcribe_audio` uses the same: the speech model for this computer is downloaded and run
//! there, and a provider's address and key are kept there. These routes pass the pages' and
//! the apps' requests on, so a recording goes from the browser to this server to cedar, and on
//! to a provider only where one was chosen.

use super::{require_models_access, ApiJson, Scoped};
use crate::error::AppError;
use axum::body::Bytes;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde_json::Value;

/// The largest recording taken: the longest one in the most wasteful format that is read.
pub const MAX_RECORDING_BYTES: usize = cedar_voice::wav::MAX_BYTES;

/// Whether voice input is on, and how far its download is. Anyone who may chat may ask: the
/// pages show the microphone by it.
pub async fn get(Scoped(state): Scoped) -> Result<Json<Value>, AppError> {
    Ok(Json(state.cedar.speech().await?))
}

/// Chooses where recordings are written down: `{"mode": "off" | "local" | "remote",
/// "base_url"?, "model"?, "api_key"?}`, or `{"enabled"}` as the apps send it (this computer, or
/// off). The download for this computer then runs in the background; `GET` says how far it is.
/// For whoever may manage the models: it decides what the server downloads and runs, and which
/// provider recordings are sent to.
pub async fn put(Scoped(state): Scoped, headers: HeaderMap, ApiJson(body): ApiJson<Value>) -> Result<(StatusCode, Json<Value>), AppError> {
    require_models_access(&state, &headers)?;
    if !body["mode"].is_string() && !body["enabled"].is_boolean() {
        return Err(AppError::BadRequest("mode is missing: off, local or remote".into()));
    }
    let (code, status) = state.cedar.set_speech(&body).await?;
    Ok((code, Json(status)))
}

/// Deletes what was downloaded for speech to text on this computer; if that was the choice,
/// voice input is off.
pub async fn remove(Scoped(state): Scoped, headers: HeaderMap) -> Result<Json<Value>, AppError> {
    require_models_access(&state, &headers)?;
    Ok(Json(state.cedar.remove_speech().await?))
}

/// Writes a recording down. The body is the recording itself, a WAV file (16-bit PCM, best at
/// 16,000 samples a second on one channel, at most two minutes); the answer is `{"text"}`, empty
/// when nothing was said.
pub async fn transcribe(Scoped(state): Scoped, recording: Bytes) -> Result<Json<Value>, AppError> {
    Ok(Json(state.cedar.transcribe(recording.to_vec()).await?))
}
