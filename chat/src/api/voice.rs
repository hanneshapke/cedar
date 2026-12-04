//! Voice input over HTTP (see `crate::voice`): whether it is on, turning it on and off, and
//! writing a recording down.

use super::{require_models_access, ApiJson, Scoped};
use crate::error::AppError;
use crate::voice::{Refusal, Status};
use axum::body::Bytes;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

/// The largest recording taken: the longest one in the most wasteful format that is read.
pub const MAX_RECORDING_BYTES: usize = cedar_voice::wav::MAX_BYTES;

/// Whether voice input is on, and how far its download is. Anyone who may chat may ask: the
/// pages show the microphone by it.
pub async fn get(Scoped(state): Scoped) -> Json<Status> {
    Json(state.voice.status())
}

#[derive(Deserialize)]
pub struct Body {
    enabled: bool,
}

/// Turns voice input on (the download then runs in the background; `GET` says how far it is) or
/// off. For whoever may manage the models: it changes what this server downloads and runs.
pub async fn put(Scoped(state): Scoped, headers: HeaderMap, ApiJson(body): ApiJson<Body>) -> Result<(StatusCode, Json<Status>), AppError> {
    require_models_access(&state, &headers)?;
    if body.enabled && state.voice.status().state == crate::voice::State::Unsupported {
        return Err(AppError::Conflict("Cedar has no speech program for this kind of computer (CHAT_VOICE_COMMAND can name one)".into()));
    }
    state.voice.set_enabled(body.enabled).await.map_err(|e| AppError::Internal(anyhow::anyhow!("saving the voice setting: {e}")))?;
    let status = state.voice.status();
    let code = if status.state == crate::voice::State::Installing { StatusCode::ACCEPTED } else { StatusCode::OK };
    Ok((code, Json(status)))
}

/// Turns voice input off and deletes what was downloaded for it.
pub async fn remove(Scoped(state): Scoped, headers: HeaderMap) -> Result<Json<Status>, AppError> {
    require_models_access(&state, &headers)?;
    state.voice.remove().await.map_err(|e| AppError::Internal(anyhow::anyhow!("removing voice input: {e}")))?;
    Ok(Json(state.voice.status()))
}

/// Writes a recording down. The body is the recording itself, a WAV file (16-bit PCM, best at
/// 16,000 samples a second on one channel, at most two minutes); the answer is `{"text"}`, empty
/// when nothing was said.
pub async fn transcribe(Scoped(state): Scoped, recording: Bytes) -> Result<Json<Value>, AppError> {
    match state.voice.transcribe(&recording).await {
        Ok(text) => Ok(Json(json!({ "text": text }))),
        Err(Refusal::NotReady) => Err(AppError::Conflict("voice input is not turned on (Settings -> Voice)".into())),
        Err(Refusal::Audio(e)) => Err(AppError::BadRequest(e.to_string())),
        Err(Refusal::Failed(e)) => Err(AppError::Unavailable(e)),
    }
}
