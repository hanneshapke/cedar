//! Voice input over HTTP: whether it is on, turning it on and off, and writing a recording down.
//! cedar does all of it (its `src/media/speech.rs`): the speech program and the model are
//! downloaded and run there, since the agent's `transcribe_audio` uses them too. These routes
//! pass the pages' and the apps' requests on, so a recording goes from the browser to this
//! server to cedar, and nowhere else.

use super::{require_models_access, ApiJson, Scoped};
use crate::error::AppError;
use axum::body::Bytes;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::Value;

/// The largest recording taken: the longest one in the most wasteful format that is read.
pub const MAX_RECORDING_BYTES: usize = cedar_voice::wav::MAX_BYTES;

/// Whether voice input is on, and how far its download is. Anyone who may chat may ask: the
/// pages show the microphone by it.
pub async fn get(Scoped(state): Scoped) -> Result<Json<Value>, AppError> {
    Ok(Json(state.cedar.speech().await?))
}

#[derive(Deserialize)]
pub struct Body {
    enabled: bool,
}

/// Turns voice input on (the download then runs in the background; `GET` says how far it is) or
/// off. For whoever may manage the models: it changes what the server downloads and runs.
pub async fn put(Scoped(state): Scoped, headers: HeaderMap, ApiJson(body): ApiJson<Body>) -> Result<(StatusCode, Json<Value>), AppError> {
    require_models_access(&state, &headers)?;
    let (code, status) = state.cedar.set_speech(body.enabled).await?;
    Ok((code, Json(status)))
}

/// Turns voice input off and deletes what was downloaded for it.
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
