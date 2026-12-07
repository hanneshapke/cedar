//! The badge beside the message box (`static/confidential.js`): whether the model runs in the
//! attested confidential VM, and acknowledging a failed receipt. See [`crate::confidential`].

use super::{require_models_access, Scoped};
use crate::error::AppError;
use axum::http::HeaderMap;
use axum::Json;
use serde_json::{json, Value};

/// `{configured: false}` without `CHAT_CONFIDENTIAL_PROXY`; otherwise what
/// [`crate::confidential::Gate::status`] says. Anyone who may chat may ask.
pub async fn get(Scoped(state): Scoped) -> Result<Json<Value>, AppError> {
    Ok(Json(match &state.confidential {
        None => json!({ "configured": false }),
        Some(gate) => gate.status().await,
    }))
}

/// Stops counting the receipts that failed so far, for whoever may manage the models: someone
/// looked into it. A receipt that fails later counts again. `404` without a confidential model.
pub async fn acknowledge(Scoped(state): Scoped, headers: HeaderMap) -> Result<Json<Value>, AppError> {
    require_models_access(&state, &headers)?;
    match &state.confidential {
        None => Err(AppError::NotFound("no confidential model")),
        Some(gate) => Ok(Json(gate.acknowledge().await)),
    }
}
