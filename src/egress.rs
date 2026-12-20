//! What leaves cedar: where the records of requests to outside APIs go (see the `cedar-egress`
//! crate, which makes them), and how they are shown.
//!
//! Every request made for someone is made inside a scope that names them: a run's
//! ([`crate::manager`]), or an API request's ([`in_scope`]). What cedar does for no one (a
//! webhook's delivery loop) is recorded under no owner and shown to nobody.

use crate::auth::Owner;
use crate::store::Store;
use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::Response;
use cedar_egress::{Call, Scope, Sink};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

/// How long a record is kept.
pub const KEEP: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// What `EGRESS_LOG` says: keep the records (the default), keep none, or keep those of requests
/// to this computer too (`all`: for tests, whose every server is local).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    On,
    All,
}

/// The sink that writes to cedar's database, each record in a task of its own so the request it
/// is about never waits for the database.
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
        let store = self.store.clone();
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

/// The scope of what `owner` has cedar do, when records are kept.
pub fn scope_for(sink: &Option<Arc<dyn Sink>>, owner: &str) -> Option<Scope> {
    sink.as_ref().map(|s| Scope::new(s.clone(), owner))
}

/// Middleware: what a request to the API sends out is recorded as its owner's.
pub async fn in_scope(State(sink): State<Option<Arc<dyn Sink>>>, request: Request, next: Next) -> Response {
    let owner = request.extensions().get::<Owner>().map(|o| o.0.clone()).unwrap_or_default();
    cedar_egress::scope_opt(scope_for(&sink, &owner), next.run(request)).await
}

/// A record as the API gives it. `tool_off`: the owner switched the tool that made it off.
pub fn call_json(id: i64, call: &Call, off: &std::collections::HashSet<String>) -> Value {
    json!({
        "id": id,
        "tool": call.tool,
        "tool_off": call.tool.as_ref().is_some_and(|t| off.contains(t)),
        "api": call.api,
        "host": call.host,
        "method": call.method,
        "url": call.url,
        "request": call.request,
        "status": call.status,
        "response": call.response,
        "error": call.error,
        "started_at": crate::store::to_dt(call.started_at),
        "duration_ms": call.duration_ms,
        "run_id": call.run_id,
    })
}
