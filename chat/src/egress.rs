//! What leaves cedar-chat: the records of its own requests to outside APIs (see the
//! `cedar-egress` crate, which makes them), kept per user, and Settings -> External requests,
//! which shows them beside what cedar recorded of its tools.
//!
//! Requests to cedar itself are not external and are not recorded.

use crate::api::AppState;
use crate::store::Store;
use cedar_egress::{Call, Scope, Sink};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

/// How long a record is kept.
pub const KEEP: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// What `CHAT_EGRESS_LOG` says: keep the records (the default), keep none, or keep those of
/// requests to this computer too (`all`: for tests, whose every server is local).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    On,
    All,
}

/// The sink that writes to cedar-chat's database, each record in a task of its own so the
/// request it is about never waits for the database.
pub struct Log {
    store: Store,
    local: bool,
}

impl Log {
    /// `None` when the records are turned off.
    pub fn sink(store: Store, mode: Mode) -> Option<Arc<dyn Sink>> {
        match mode {
            Mode::Off => None,
            Mode::On => Some(Arc::new(Self { store, local: false })),
            Mode::All => Some(Arc::new(Self { store, local: true })),
        }
    }
}

impl Sink for Log {
    fn record(&self, call: Call) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else { return };
        let Ok(user) = Uuid::parse_str(&call.owner) else { return };
        let store = self.store.as_user(user);
        runtime.spawn(async move {
            if let Err(e) = store.insert_egress_call(&call, KEEP).await {
                tracing::warn!(api = %call.api, error = %format!("{e:#}"), "could not keep the record of an outside request");
            }
        });
    }

    fn records_local(&self) -> bool {
        self.local
    }
}

impl AppState {
    /// The scope of what this state's user has cedar-chat send out, when records are kept.
    pub fn egress_scope(&self) -> Option<Scope> {
        self.egress.as_ref().map(|sink| Scope::new(sink.clone(), self.user().to_string()))
    }

    /// Send `request` to the outside API people know as `api`, recorded as this state's user's.
    pub async fn send_out(&self, api: &str, request: reqwest::RequestBuilder) -> reqwest::Result<reqwest::Response> {
        cedar_egress::scope_opt(self.egress_scope(), cedar_egress::send(api, request)).await
    }
}

/// A record of cedar-chat's own as `GET /api/egress` gives it: the shape of cedar's, with no
/// tool. Ids are prefixed by where the record is kept, so the two kinds never share one.
pub fn own_json(id: i64, call: &Call) -> Value {
    json!({
        "id": format!("s{id}"),
        "tool": null,
        "tool_off": false,
        "api": call.api,
        "host": call.host,
        "method": call.method,
        "url": call.url,
        "request": call.request,
        "status": call.status,
        "response": call.response,
        "error": call.error,
        "started_at": chrono::DateTime::from_timestamp_millis(call.started_at).unwrap_or_default(),
        "started_ms": call.started_at,
        "duration_ms": call.duration_ms,
        "run_id": null,
    })
}

/// One of cedar's records as `GET /api/egress` gives it: its id prefixed, and when it started
/// as a number to sort by.
pub fn cedar_json(mut call: Value) -> Value {
    call["id"] = json!(format!("c{}", call["id"]));
    let started = call["started_at"].as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map(|d| d.timestamp_millis());
    call["started_ms"] = json!(started.unwrap_or_default());
    call
}
