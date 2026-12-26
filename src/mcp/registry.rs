//! The MCP servers an admin added, as cedar runs them: one [`ServerRuntime`] each, with its
//! connection, its circuit breaker, its concurrency limit and the tools it offers now. Rebuilt
//! from the store by [`McpRegistry::sync`]; a runtime whose configuration didn't change is kept,
//! so its connection, its listing and its breaker survive a reload.

use super::review::{self, Sha};
use super::store::{ListedTool, McpServerRow, McpToolRow, SyncReport};
use super::transport::{Annotations, McpError, McpTransport, RmcpTransport};
use super::{
    acl, McpAuth, StaticHeaders, BREAKER_OPEN_FOR, BREAKER_PROBE_FOR, BREAKER_THRESHOLD,
    DISCOVERY_TTL_MAX, DISCOVERY_TTL_MIN, MAX_TOOLS_PER_SERVER, MSG_BREAKER_OPEN, MSG_BUSY,
    PROBE_TIMEOUT, SERVER_CONCURRENCY,
};
use crate::config::Config;
use crate::secrets::{self, SecretStore};
use crate::store::{now_ms, Store};
use crate::tools::{Effects, McpTool, ServerOrigin};
use arc_swap::ArcSwap;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;

/// When a server's tools need the user's OK: only those that write (the default), or all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Approvals {
    Writes,
    Always,
}

impl Approvals {
    pub fn parse(s: &str) -> Self {
        match s {
            "always" => Approvals::Always,
            "writes" => Approvals::Writes,
            other => {
                tracing::warn!(approvals = other, "unknown MCP approvals setting; using writes");
                Approvals::Writes
            }
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Approvals::Writes => "writes",
            Approvals::Always => "always",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ServerStatus {
    /// `unauthorized` or `unreachable`; None after a listing that worked.
    pub last_error_kind: Option<&'static str>,
    pub last_checked_at: Option<i64>,
}

#[derive(Debug, Clone, Copy)]
enum Breaker {
    Closed { fails: u32 },
    Open { until: Instant },
    HalfOpen { until: Instant },
}

/// A server's circuit breaker and its limit of calls in flight.
pub struct ServerHealth {
    /// The server's id, for the logs.
    server: String,
    sem: Arc<Semaphore>,
    state: Mutex<Breaker>,
}

impl ServerHealth {
    pub fn new(server: &str) -> Self {
        Self {
            server: server.into(),
            sem: Arc::new(Semaphore::new(SERVER_CONCURRENCY)),
            state: Mutex::new(Breaker::Closed { fails: 0 }),
        }
    }

    /// Whether a request may go to the server now. After `BREAKER_OPEN_FOR`, one request at a
    /// time is let through, until one works.
    pub fn allow(&self) -> bool {
        let now = Instant::now();
        let mut state = self.state.lock().unwrap();
        match *state {
            Breaker::Closed { .. } => true,
            Breaker::Open { until } | Breaker::HalfOpen { until } if now >= until => {
                *state = Breaker::HalfOpen { until: now + BREAKER_PROBE_FOR };
                true
            }
            Breaker::Open { .. } | Breaker::HalfOpen { .. } => false,
        }
    }

    pub fn success(&self) {
        *self.state.lock().unwrap() = Breaker::Closed { fails: 0 };
    }

    pub fn failure(&self) {
        let now = Instant::now();
        let mut state = self.state.lock().unwrap();
        *state = match *state {
            Breaker::Closed { fails } if fails + 1 >= BREAKER_THRESHOLD => {
                tracing::warn!(server = %self.server, until = ?(now + BREAKER_OPEN_FOR), "MCP breaker open");
                Breaker::Open { until: now + BREAKER_OPEN_FOR }
            }
            Breaker::Closed { fails } => Breaker::Closed { fails: fails + 1 },
            Breaker::HalfOpen { .. } => Breaker::Open { until: now + BREAKER_OPEN_FOR },
            open @ Breaker::Open { .. } => open,
        };
    }

    /// Record what a request's error says of the server: a JSON-RPC error, a call refused for a
    /// scope the token lacks, or cedar's own limit say nothing.
    pub fn record(&self, outcome: Result<(), &McpError>) {
        match outcome {
            Ok(()) | Err(McpError::Rpc { .. } | McpError::InsufficientScope(_)) => self.success(),
            Err(McpError::NotSent(m)) if m == MSG_BUSY => self.release_probe(),
            Err(_) => self.failure(),
        }
    }

    /// The request let through to see whether the server is back never went: let the next one go.
    fn release_probe(&self) {
        let mut state = self.state.lock().unwrap();
        if let Breaker::HalfOpen { .. } = *state {
            *state = Breaker::Open { until: Instant::now() };
        }
    }

    pub fn is_open(&self) -> bool {
        matches!(*self.state.lock().unwrap(), Breaker::Open { until } if Instant::now() < until)
    }

    /// A permit to call the server, waiting at most `timeout`.
    pub async fn permit(&self, timeout: Duration) -> Result<OwnedSemaphorePermit, McpError> {
        match tokio::time::timeout(timeout, self.sem.clone().acquire_owned()).await {
            Ok(Ok(p)) => Ok(p),
            _ => Err(McpError::NotSent(MSG_BUSY.into())),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RefreshError {
    #[error(transparent)]
    Mcp(#[from] McpError),
    #[error("cedar could not save the tool list: {0:#}")]
    Store(anyhow::Error),
}

pub struct ServerRuntime {
    pub id: String,
    pub label: String,
    pub approvals: Approvals,
    pub enabled: bool,
    pub fingerprint: Sha,
    tool_filter: Vec<String>,
    /// fingerprint + header values: the runtime is rebuilt when this changes.
    key: [u8; 32],
    transport: Arc<dyn McpTransport>,
    pub health: ServerHealth,
    /// The tools offered now, rebuilt from the store after each listing or review.
    offered: ArcSwap<Vec<Arc<McpTool>>>,
    /// When the tools were last listed, and for how long that listing holds.
    listed: Mutex<Option<(Instant, Duration)>>,
    /// One listing at a time.
    refresh: tokio::sync::Mutex<()>,
    status: Mutex<ServerStatus>,
    /// cedar signs in to the server with OAuth (an admin saved a client for it).
    signs_in: bool,
}

impl ServerRuntime {
    pub fn new(row: &McpServerRow, transport: Arc<dyn McpTransport>, key: [u8; 32]) -> Self {
        Self {
            id: row.id.clone(),
            label: row.label.clone(),
            approvals: Approvals::parse(&row.approvals),
            enabled: row.enabled,
            fingerprint: row.fingerprint.clone(),
            tool_filter: row.tool_filter.clone(),
            key,
            transport,
            health: ServerHealth::new(&row.id),
            offered: ArcSwap::from_pointee(Vec::new()),
            listed: Mutex::new(None),
            refresh: tokio::sync::Mutex::new(()),
            status: Mutex::new(ServerStatus {
                last_error_kind: match row.last_error_kind.as_deref() {
                    Some("unauthorized") => Some("unauthorized"),
                    Some(_) => Some("unreachable"),
                    None => None,
                },
                last_checked_at: row.last_checked_at,
            }),
            signs_in: false,
        }
    }

    /// The server signs in with OAuth and cedar isn't signed in: it never was (the server was
    /// never listed), or the server has refused the sign-in since. Whether its breaker rests it
    /// after the calls refused doesn't change that.
    pub fn waits_for_sign_in(&self) -> bool {
        if !self.signs_in || !self.enabled {
            return false;
        }
        let s = self.status.lock().unwrap();
        matches!((s.last_error_kind, s.last_checked_at), (Some("unauthorized"), _) | (None, None))
    }

    pub fn transport(&self) -> Arc<dyn McpTransport> {
        self.transport.clone()
    }

    /// Whether `remote` is offered now with exactly this definition.
    pub fn offers(&self, remote: &str, sha: &str) -> bool {
        self.offered.load().iter().any(|t| t.mcp_origin().is_some_and(|o| o.remote_name == remote && o.sha == sha))
    }

    pub fn offered(&self) -> Arc<Vec<Arc<McpTool>>> {
        self.offered.load_full()
    }

    /// Forget the listing, so the next run or refresh lists again.
    pub fn invalidate(&self) {
        *self.listed.lock().unwrap() = None;
    }

    /// The server refused cedar's credentials on a call, renewed or not: it shows as after a
    /// listing it refused (waiting for a sign-in, when cedar signs in to it) until the next
    /// listing, or a call that goes through.
    pub fn refused(&self) {
        *self.status.lock().unwrap() = ServerStatus { last_error_kind: Some("unauthorized"), last_checked_at: Some(now_ms()) };
    }

    /// A call went through: the server took cedar's credentials, whatever it refused before.
    pub fn answered(&self) {
        let mut s = self.status.lock().unwrap();
        if s.last_error_kind == Some("unauthorized") {
            *s = ServerStatus { last_error_kind: None, last_checked_at: Some(now_ms()) };
        }
    }

    fn fresh(&self) -> bool {
        self.listed.lock().unwrap().is_some_and(|(at, ttl)| at.elapsed() < ttl)
    }

    pub fn status(&self) -> &'static str {
        if !self.enabled {
            return "disabled";
        }
        if self.health.is_open() {
            return "open_breaker";
        }
        let s = self.status.lock().unwrap();
        match (s.last_error_kind, s.last_checked_at) {
            (Some(kind), _) => kind,
            (None, None) => "unchecked",
            (None, Some(_)) => "ready",
        }
    }

    /// List the server's tools again unless the last listing still holds (or `force`), apply it
    /// to the store, and rebuild what is offered.
    pub async fn refresh(self: &Arc<Self>, store: &Store, force: bool, taken: &HashSet<String>) -> Result<SyncReport, RefreshError> {
        if !force && self.fresh() {
            return Ok(SyncReport::unchanged());
        }
        if !force && !self.health.allow() {
            return Err(McpError::NotSent(MSG_BREAKER_OPEN.into()).into());
        }
        let _g = self.refresh.lock().await;
        if !force && self.fresh() {
            return Ok(SyncReport::unchanged());
        }
        // The listing this one waited for may have just failed and opened the breaker.
        if !force && self.health.is_open() {
            return Err(McpError::NotSent(MSG_BREAKER_OPEN.into()).into());
        }
        let found = async {
            let info = self.transport.discover(PROBE_TIMEOUT).await?;
            let listing = self.transport.list_tools(PROBE_TIMEOUT).await?;
            Ok::<_, McpError>((info, listing))
        }
        .await;
        let (info, listing) = match found {
            Ok(found) => found,
            Err(e) => {
                self.health.failure();
                if let Err(se) = store.mcp_server_checked(&self.id, Err(&e), None).await {
                    tracing::warn!(server = %self.id, error = %format!("{se:#}"), "saving an MCP server's check");
                }
                *self.status.lock().unwrap() = ServerStatus {
                    last_error_kind: Some(if matches!(e, McpError::Unauthorized) { "unauthorized" } else { "unreachable" }),
                    last_checked_at: Some(now_ms()),
                };
                tracing::warn!(server = %self.id, error = %e, "MCP server unavailable");
                return Err(e.into());
            }
        };
        self.health.success();
        let (items, note) = listed_tools(&self.fingerprint, &self.tool_filter, listing.tools.clone());
        let report = store.mcp_sync_tools(&self.id, items, taken).await.map_err(RefreshError::Store)?;
        if let Err(e) = store.mcp_server_checked(&self.id, Ok(&info), note.as_deref()).await {
            tracing::warn!(server = %self.id, error = %format!("{e:#}"), "saving an MCP server's check");
        }
        if let Some(note) = &note {
            tracing::warn!(server = %self.id, note, "MCP tools left out of a listing");
        }
        *self.status.lock().unwrap() = ServerStatus { last_error_kind: None, last_checked_at: Some(now_ms()) };
        let ttl = listing.ttl.unwrap_or(DISCOVERY_TTL_MAX).clamp(DISCOVERY_TTL_MIN, DISCOVERY_TTL_MAX);
        *self.listed.lock().unwrap() = Some((Instant::now(), ttl));
        self.rebuild_offered(store).await.map_err(RefreshError::Store)?;
        tracing::info!(
            server = %self.id, era = ?info.era, version = %info.protocol_version,
            added = report.added.len(), changed = report.changed.len(), gone = report.gone.len(),
            "MCP tools listed"
        );
        Ok(report)
    }

    /// Offer the tools the store says are approved as they are now.
    pub async fn rebuild_offered(self: &Arc<Self>, store: &Store) -> anyhow::Result<()> {
        let rows = store.mcp_tools(&self.id).await?;
        let tools = rows.iter().filter(|r| r.offered()).map(|r| Arc::new(self.tool(r))).collect();
        self.offered.store(Arc::new(tools));
        Ok(())
    }

    /// [`Self::rebuild_offered`]; when the tools can't be read, nothing is offered rather than
    /// what was before.
    async fn offer_from(self: &Arc<Self>, store: &Store) {
        if let Err(e) = self.rebuild_offered(store).await {
            tracing::warn!(server = %self.id, error = %format!("{e:#}"), "an MCP server's tools can't be read; none is offered");
            self.offered.store(Arc::new(Vec::new()));
        }
    }

    fn tool(self: &Arc<Self>, row: &McpToolRow) -> McpTool {
        let d = &row.definition;
        let annotations: Option<Annotations> = serde_json::from_value(d["annotations"].clone()).ok().flatten();
        let effects: Effects = acl::effects(row.writes_override, annotations.as_ref());
        let title = title_of(d, &row.remote_name);
        let description = acl::server_description(
            &self.label,
            d["description"].as_str().unwrap_or_default(),
            row.description_override.as_deref(),
        );
        let schema = acl::input_schema(&d["inputSchema"]).unwrap_or_else(|_| serde_json::json!({ "type": "object", "properties": {} }));
        McpTool::for_server(
            row.name.clone(),
            description,
            schema,
            ServerOrigin {
                server_id: self.id.clone(),
                label: self.label.clone(),
                remote_name: row.remote_name.clone(),
                title,
                sha: row.definition_sha.clone(),
                effects,
                approvals: self.approvals,
                runtime: Arc::downgrade(self),
            },
            self.transport.clone(),
        )
    }
}

/// The tools of a listing cedar keeps: those the filter names, each remote name once (the first
/// listed), at most `MAX_TOOLS_PER_SERVER`; and what was left out, to show the admin.
pub fn listed_tools(fingerprint: &str, filter: &[String], tools: Vec<super::RemoteTool>) -> (Vec<ListedTool>, Option<String>) {
    let all = filter.iter().any(|t| t == "*");
    let mut seen = HashSet::new();
    let mut twice = 0;
    let kept: Vec<super::RemoteTool> = tools
        .into_iter()
        .filter(|t| all || filter.contains(&t.name))
        .filter(|t| {
            let first = seen.insert(t.name.clone());
            twice += usize::from(!first);
            first
        })
        .collect();
    let mut notes = Vec::new();
    if twice > 0 {
        notes.push(format!("the server lists {twice} tool name(s) more than once; only the first of each is kept"));
    }
    if kept.len() > MAX_TOOLS_PER_SERVER {
        notes.push(format!("the server lists {} tools; only the first {MAX_TOOLS_PER_SERVER} are kept", kept.len()));
    }
    let listed = kept
        .into_iter()
        .take(MAX_TOOLS_PER_SERVER)
        .map(|t| {
            let definition = review::definition(&t);
            ListedTool {
                sha: review::sha(fingerprint, &definition),
                problem: acl::input_schema(&t.input_schema).err(),
                remote_name: t.name,
                definition,
            }
        })
        .collect();
    (listed, (!notes.is_empty()).then(|| notes.join("; ")))
}

/// What the user is shown of a tool: the annotations' title, the tool's, or its name made
/// readable.
pub fn title_of(definition: &serde_json::Value, remote: &str) -> String {
    definition["annotations"]["title"]
        .as_str()
        .or_else(|| definition["title"].as_str())
        .map(str::to_string)
        .unwrap_or_else(|| humanize(remote))
}

/// `create_issue` → `Create issue`.
fn humanize(name: &str) -> String {
    let spaced: String = name.chars().map(|c| if c == '_' || c == '-' { ' ' } else { c }).collect();
    let mut chars = spaced.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// What a run sees of the admin's servers: the tools offered now, and every server's state.
#[derive(Clone, Default)]
pub struct McpSnapshot {
    pub tools: Vec<Arc<McpTool>>,
    pub servers: Vec<ServerCard>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ServerCard {
    pub id: String,
    pub label: String,
    pub status: &'static str,
    /// An admin has to sign cedar in to the server (see [`ServerRuntime::waits_for_sign_in`]).
    pub sign_in: bool,
}

pub struct McpRegistry {
    cfg: Arc<Config>,
    servers: ArcSwap<HashMap<String, Arc<ServerRuntime>>>,
    /// The lock of each server's OAuth tokens (see [`Self::oauth_lock`]).
    oauth_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl McpRegistry {
    pub fn new(cfg: Arc<Config>) -> Self {
        Self { cfg, servers: ArcSwap::from_pointee(HashMap::new()), oauth_locks: Mutex::default() }
    }

    /// The lock of a server's OAuth tokens. Every [`super::oauth::OAuthAuth`] of the server holds
    /// it while it reads, renews and saves them, since a refresh token may be good for one use only.
    pub fn oauth_lock(&self, server: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.oauth_locks.lock().unwrap().entry(server.to_string()).or_default().clone()
    }

    pub fn get(&self, id: &str) -> Option<Arc<ServerRuntime>> {
        self.servers.load().get(id).cloned()
    }

    /// Bring the runtimes in line with the store's servers.
    pub async fn sync(&self, store: &Store, secrets: Option<&SecretStore>) -> anyhow::Result<()> {
        let rows = if self.cfg.mcp { store.mcp_servers().await? } else { Vec::new() };
        let current = self.servers.load_full();
        let mut next = HashMap::new();
        for mut row in rows {
            let headers = match self.header_values(&row, secrets).await {
                Ok(h) => h,
                Err(e) => {
                    tracing::warn!(server = %row.id, error = %format!("{e:#}"), "a saved header of an MCP server can't be read");
                    row.enabled = false;
                    row.last_error_kind = Some("unreachable".into());
                    Vec::new()
                }
            };
            // Saved while MCP_ALLOW_PRIVATE was on, or from a file read before the check existed.
            if let Err(e) = super::validate::url_syntax(&row.url, self.cfg.mcp_allow_private) {
                tracing::warn!(server = %row.id, error = %e, "an MCP server's URL is refused; it is left off");
                row.enabled = false;
                row.last_error_kind = Some("unreachable".into());
            }
            // A server signed in to with OAuth: its tokens are read at each request.
            let oauth = match (secrets, row.source.as_str()) {
                (Some(s), "api") => match super::oauth::saved_client(s, &row.id).await {
                    Ok(client) => client.map(|c| (c, s.clone())),
                    Err(e) => {
                        tracing::warn!(server = %row.id, error = %format!("{e:#}"), "an MCP server's OAuth client can't be read");
                        row.enabled = false;
                        row.last_error_kind = Some("unreachable".into());
                        None
                    }
                },
                _ => None,
            };
            let mut hasher = Sha256::new();
            hasher.update(row.fingerprint.as_bytes());
            for (k, v) in &headers {
                hasher.update([0]);
                hasher.update(k.as_bytes());
                hasher.update([0]);
                hasher.update(v.as_bytes());
            }
            if let Some((client, _)) = &oauth {
                hasher.update([1]);
                hasher.update(client.id.as_bytes());
                // Another authorization server is another sign-in: the runtime starts again from
                // what the server's row says.
                hasher.update([0]);
                hasher.update(client.issuer.as_bytes());
            }
            let key: [u8; 32] = hasher.finalize().into();
            if let Some(rt) = current.get(&row.id).filter(|rt| {
                rt.key == key && rt.enabled == row.enabled && rt.label == row.label && rt.approvals == Approvals::parse(&row.approvals)
            }) {
                rt.offer_from(store).await;
                next.insert(row.id.clone(), rt.clone());
                continue;
            }
            // One server that can't be set up leaves the others as they are, and offers nothing.
            let made = super::validate::headers(&headers).map_err(anyhow::Error::msg).and_then(|pairs| {
                let http = super::http::mcp_http_client(self.cfg.mcp_allow_private)?;
                let auth: Arc<dyn McpAuth> = match &oauth {
                    Some((_, secrets)) => Arc::new(super::oauth::OAuthAuth::new(
                        &row.id,
                        &row.url,
                        secrets.clone(),
                        http.clone(),
                        pairs,
                        self.oauth_lock(&row.id),
                    )),
                    None => Arc::new(StaticHeaders::new(pairs)),
                };
                Ok(Arc::new(RmcpTransport::new(row.url.as_str(), http, auth)))
            });
            let transport = match made {
                Ok(t) => t,
                Err(e) => {
                    tracing::warn!(server = %row.id, error = %format!("{e:#}"), "an MCP server can't be set up; its tools are not offered");
                    continue;
                }
            };
            let mut rt = ServerRuntime::new(&row, transport, key);
            rt.signs_in = oauth.is_some();
            let rt = Arc::new(rt);
            rt.offer_from(store).await;
            next.insert(row.id.clone(), rt);
        }
        self.servers.store(Arc::new(next));
        Ok(())
    }

    /// The header values of a server: from the secrets (`api`) or the file (`file`).
    async fn header_values(&self, row: &McpServerRow, secrets: Option<&SecretStore>) -> anyhow::Result<Vec<(String, String)>> {
        if row.source == "file" {
            return Ok(self
                .cfg
                .mcp_file_servers
                .iter()
                .find(|f| f.id == row.id)
                .map(|f| f.headers.clone())
                .unwrap_or_default());
        }
        let mut out = Vec::new();
        for name in &row.header_names {
            let secrets = secrets.ok_or_else(|| anyhow::anyhow!("CEDAR_SECRET_KEY is not set"))?;
            let value = secrets
                .get(&secrets::mcp_header(&row.id, name))
                .await?
                .ok_or_else(|| anyhow::anyhow!("the value of {name} is not saved"))?;
            out.push((name.clone(), value));
        }
        Ok(out)
    }

    /// List every enabled server whose listing is stale, waiting at most `budget`; the listings
    /// that take longer go on in the background and serve the next run. A token renewed for a
    /// listing is recorded as the caller's (see `cedar_egress`), the run that asks for its tools.
    pub async fn refresh_all(&self, store: Store, budget: Duration, taken: Arc<HashSet<String>>) {
        let scope = cedar_egress::current();
        let handles: Vec<_> = self
            .servers
            .load()
            .values()
            .filter(|rt| rt.enabled)
            .cloned()
            .map(|rt| {
                let store = store.clone();
                let taken = taken.clone();
                tokio::spawn(cedar_egress::scope_opt(scope.clone(), async move {
                    if let Err(e) = rt.refresh(&store, false, &taken).await {
                        tracing::debug!(server = %rt.id, error = %e, "MCP listing failed");
                    }
                }))
            })
            .collect();
        let _ = tokio::time::timeout(budget, futures_util::future::join_all(handles)).await;
    }

    /// The tools offered now by every enabled server (by server id, then the server's order), and
    /// a card per server.
    pub fn snapshot(&self) -> McpSnapshot {
        let servers = self.servers.load();
        let mut ids: Vec<&String> = servers.keys().collect();
        ids.sort();
        let mut snap = McpSnapshot::default();
        for id in ids {
            let rt = &servers[id];
            if rt.enabled {
                snap.tools.extend(rt.offered().iter().cloned());
            }
            snap.servers.push(ServerCard {
                id: rt.id.clone(),
                label: rt.label.clone(),
                status: rt.status(),
                sign_in: rt.waits_for_sign_in(),
            });
        }
        snap
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn the_breaker_opens_and_closes() {
        let h = ServerHealth::new("t");
        for _ in 0..10 {
            h.record(Err(&McpError::NotSent(MSG_BUSY.into())));
        }
        assert!(h.allow() && !h.is_open(), "cedar's own limit is not the server's failure");
        for _ in 0..BREAKER_THRESHOLD {
            assert!(h.allow());
            h.failure();
        }
        assert!(h.is_open() && !h.allow());
        tokio::time::advance(BREAKER_OPEN_FOR).await;
        assert!(h.allow(), "one probe after the pause");
        assert!(!h.allow(), "and only one");
        tokio::time::advance(BREAKER_PROBE_FOR).await;
        assert!(h.allow(), "a probe that never concluded lets another through");
        h.record(Err(&McpError::NotSent(MSG_BUSY.into())));
        assert!(h.allow(), "and one that never went lets the next through at once");
        h.success();
        assert!(h.allow() && h.allow());
    }

    #[test]
    fn names_are_humanized() {
        assert_eq!(humanize("create_issue"), "Create issue");
        assert_eq!(humanize("list-all"), "List all");
    }
}
