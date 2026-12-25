//! The port the rest of cedar talks to MCP servers through ([`McpTransport`]), its types, and its
//! one adapter, [`RmcpTransport`]. Only this file and `http.rs` use rmcp.

use super::http::{CedarHttp, CedarHttpError};
use super::{McpAuth, Prepared, MAX_LIST_PAGES, PROBE_TIMEOUT};
use async_trait::async_trait;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ClientCapabilities, ClientConfig,
    ContentBlock, Implementation, PaginatedRequestParams, ProtocolVersion, ResourceContents,
};
use rmcp::service::{ClientInitializeError, ClientLifecycleMode, ClientServiceExt, RunningService};
use rmcp::transport::streamable_http_client::{
    InsufficientScopeError, StreamableHttpClientTransport, StreamableHttpClientTransportConfig,
    StreamableHttpError,
};
use rmcp::{RoleClient, ServiceError};
use serde_json::Value;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Which version of the protocol a server speaks: 2026-07-28 and later without sessions, or the
/// `initialize` handshake before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Era {
    Modern,
    Legacy,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ServerInfo {
    pub era: Era,
    /// "2026-07-28", "2025-11-25", ...
    pub protocol_version: String,
    /// `serverInfo.name`, cut to 128 characters.
    pub name: Option<String>,
    /// `serverInfo.version`, cut to 64.
    pub version: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Annotations {
    pub title: Option<String>,
    pub read_only: Option<bool>,
    pub destructive: Option<bool>,
    pub idempotent: Option<bool>,
    pub open_world: Option<bool>,
}

/// A tool as the server lists it, before cedar decides anything about it.
#[derive(Debug, Clone, PartialEq)]
pub struct RemoteTool {
    pub name: String,
    pub title: Option<String>,
    /// "" when the server gives none.
    pub description: String,
    /// As the server sent it.
    pub input_schema: Value,
    pub output_schema: Option<Value>,
    pub annotations: Option<Annotations>,
}

/// Every tool a server lists, and for how long that list holds (`ttlMs`, the shortest of its
/// pages), when the server says.
#[derive(Debug, Clone, PartialEq)]
pub struct Listing {
    pub tools: Vec<RemoteTool>,
    pub ttl: Option<Duration>,
}

/// One block of what a call returned.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Text(String),
    /// `data` is the base64 the server sent.
    Image { mime: String, data: String },
    Audio { mime: String, bytes: usize },
    ResourceText { uri: String, text: String },
    ResourceBlob { uri: String, mime: Option<String>, bytes: usize },
    Link { uri: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct RemoteResult {
    pub content: Vec<Block>,
    pub structured: Option<Value>,
    pub is_error: bool,
}

impl RemoteResult {
    /// The result as the record of what left shows it: its text, and what else came by kind.
    fn record_text(&self) -> String {
        let parts: Vec<String> = self
            .content
            .iter()
            .map(|b| match b {
                Block::Text(t) => t.clone(),
                Block::Image { mime, data } => format!("<{mime}, {} bytes of base64>", data.len()),
                Block::Audio { mime, bytes } => format!("<{mime}, {bytes} bytes>"),
                Block::ResourceText { uri, text } => format!("{uri}\n{text}"),
                Block::ResourceBlob { uri, bytes, .. } => format!("<{uri}, {bytes} bytes>"),
                Block::Link { uri } => uri.clone(),
            })
            .collect();
        match (&self.structured, parts.is_empty()) {
            (Some(v), true) => v.to_string(),
            _ => parts.join("\n"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum CallOutcome {
    Complete(RemoteResult),
    /// The server asked for input cedar can't give (`resultType: input_required`).
    InputRequired,
}

/// Why a request failed, by what cedar may do next.
#[derive(Debug, thiserror::Error)]
pub enum McpError {
    /// The server did not get the request, or refused it before doing anything: safe to retry.
    #[error("{0}")]
    NotSent(String),
    /// The credentials were refused (401/403), after the one retry `McpAuth::invalidate` allows.
    /// No status code: what rmcp reports of a refusal carries none.
    #[error("the MCP server refused cedar's credentials")]
    Unauthorized,
    /// The server took the credentials but refused this call for a scope they lack (403
    /// `insufficient_scope`, RFC 6750 §3.1), with the scope it named: a renewed token has the
    /// same scopes, and the server's other tools may work. A listing refused so is
    /// [`Self::Unauthorized`]: without its list, nothing of the server can be used.
    #[error("the MCP server refused this call: cedar's sign-in lacks the scope it needs{}", scope_named(.0))]
    InsufficientScope(Option<String>),
    /// The server answered with a JSON-RPC error.
    #[error("{message} (code {code})")]
    Rpc { code: i32, message: String },
    /// The request may have reached the server and its outcome is unknown: never retried.
    #[error("{0}")]
    Lost(String),
}

/// The scope a server said a call needs, cut short, for [`McpError::InsufficientScope`].
fn scope_named(scope: &Option<String>) -> String {
    scope.as_deref().map(|s| format!(" ({})", s.chars().take(128).collect::<String>())).unwrap_or_default()
}

/// How cedar reaches one MCP server.
#[async_trait]
pub trait McpTransport: Send + Sync {
    /// Connect (if not yet) and say which era and version the server speaks.
    async fn discover(&self, timeout: Duration) -> Result<ServerInfo, McpError>;
    /// Every tool the server lists, following cursors (at most `MAX_LIST_PAGES` pages).
    async fn list_tools(&self, timeout: Duration) -> Result<Listing, McpError>;
    /// One `tools/call`. `args` is always a JSON object.
    async fn call_tool(
        &self,
        name: &str,
        args: &serde_json::Map<String, Value>,
        timeout: Duration,
    ) -> Result<CallOutcome, McpError>;
}

type Conn = RunningService<RoleClient, ClientConfig>;

/// [`McpTransport`] over rmcp's streamable-HTTP client, through [`CedarHttp`]. One connection is
/// kept and reused, with the client that carries its credentials; it is dropped after any failure
/// other than a JSON-RPC error, and made again by the next request.
pub struct RmcpTransport {
    url: Arc<str>,
    http: reqwest::Client,
    auth: Arc<dyn McpAuth>,
    conn: tokio::sync::Mutex<Option<(Arc<Conn>, CedarHttp)>>,
}

/// What may be tried again after a failure, at most once per request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Retry {
    No,
    /// On a new connection: the request was refused before anything was done.
    Fresh,
    /// After `McpAuth::invalidate`, if it says a new try can differ.
    Auth,
}

/// What a request does, for what a failure means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Read,
    Call,
}

impl RmcpTransport {
    pub fn new(url: impl Into<Arc<str>>, http: reqwest::Client, auth: Arc<dyn McpAuth>) -> Self {
        Self {
            url: url.into(),
            http,
            auth,
            conn: tokio::sync::Mutex::new(None),
        }
    }

    /// The open connection, if it can carry `prepared`, or a new one that does. The lock is held
    /// while connecting, so there is one connection at a time. Connecting always gets
    /// `PROBE_TIMEOUT`, whatever the caller's timeout: rmcp waits 10 seconds on
    /// `server/discover` before it tries `initialize`.
    async fn connection(&self, prepared: &Prepared) -> Result<Arc<Conn>, (McpError, Retry)> {
        let mut kept = self.conn.lock().await;
        if let Some((conn, http)) = kept.as_ref() {
            if !conn.is_closed() && http.carry(prepared) {
                return Ok(conn.clone());
            }
        }
        let cfg = StreamableHttpClientTransportConfig::with_uri(self.url.clone())
            // cedar decides what is sent again (see `classify`); rmcp never resends on its own.
            .reinit_on_expired_session(false);
        let http = CedarHttp::new(self.http.clone(), prepared.clone());
        let transport = StreamableHttpClientTransport::with_client(http.clone(), cfg);
        let lifecycle = ClientLifecycleMode::Auto {
            preferred_versions: vec![
                ProtocolVersion::V_2026_07_28,
                ProtocolVersion::V_2025_11_25,
                ProtocolVersion::V_2025_06_18,
            ],
            legacy_version: Some(ProtocolVersion::V_2025_11_25),
        };
        // No client capability is announced: cedar answers no sampling, roots or elicitation.
        let client = ClientConfig::new(
            ClientCapabilities::default(),
            Implementation::new("cedar", env!("CARGO_PKG_VERSION")),
        );
        let made = tokio::time::timeout(PROBE_TIMEOUT, client.serve_with_lifecycle(transport, lifecycle))
            .await
            .map_err(|_| {
                (
                    McpError::NotSent("could not connect: the server did not answer in time".into()),
                    Retry::No,
                )
            })?
            .map_err(|e| classify_connect(&e))?;
        // rmcp would otherwise answer a `tools/list` it saw before from its own cache, hiding a
        // changed definition or a server that went down. cedar keeps its own (see the registry).
        made.peer()
            .set_response_cache_config(rmcp::service::ClientCacheConfig::disabled())
            .await;
        let made = Arc::new(made);
        *kept = Some((made.clone(), http));
        Ok(made)
    }

    async fn forget(&self) {
        *self.conn.lock().await = None;
    }

    /// The credentials made ready for a request ([`McpAuth::prepare`]) under the caller's scope,
    /// so a token renewed for it is recorded as the caller's: rmcp sends from tasks of its own.
    /// In a task of its own, a renewal goes on to its end when the request stops waiting for it
    /// after `timeout`, or is dropped: a refresh token may be good for one use only, and the one
    /// that replaces it is saved then.
    async fn credentials(&self, timeout: Duration) -> Result<Prepared, String> {
        let auth = self.auth.clone();
        let ready = cedar_egress::scope_opt(cedar_egress::current(), async move { auth.prepare().await });
        match tokio::time::timeout(timeout, tokio::spawn(ready)).await {
            Err(_) => Err("the credentials were not renewed in time".into()),
            Ok(Err(failed)) => Err(failed.to_string()),
            Ok(Ok(ready)) => ready.map_err(|e| format!("{e:#}")),
        }
    }

    /// Run `f` on a connection, trying again once where `classify` allows it.
    async fn run<T, F, Fut>(&self, op: Op, timeout: Duration, f: F) -> Result<T, McpError>
    where
        F: Fn(Arc<Conn>) -> Fut,
        Fut: std::future::Future<Output = Result<T, ServiceError>>,
    {
        // What the first try carried, once there is a second.
        let mut tried: Option<Prepared> = None;
        loop {
            // A renewal takes from the request's time: what is `left` is the request's own.
            let started = Instant::now();
            let prepared = self.credentials(timeout).await.map_err(McpError::NotSent)?;
            if prepared.token().is_none() && tried.as_ref().is_some_and(|t| t.token().is_some()) {
                // The sign-in has ended since the first try. Without a token, a server that
                // answers anyone would take the request as somebody else's.
                return Err(McpError::Unauthorized);
            }
            let left = timeout.saturating_sub(started.elapsed());
            let (err, retry) = match self.connection(&prepared).await {
                Ok(conn) => match tokio::time::timeout(left, f(conn)).await {
                    Ok(Ok(v)) => return Ok(v),
                    Ok(Err(e)) => classify(&e, op),
                    Err(_) => (
                        match op {
                            Op::Read => McpError::NotSent("the server did not answer in time".into()),
                            Op::Call => McpError::Lost("the server did not answer in time".into()),
                        },
                        Retry::No,
                    ),
                },
                Err(failed) => failed,
            };
            if !matches!(err, McpError::Rpc { .. }) {
                self.forget().await;
            }
            let again = tried.is_none()
                && match retry {
                    Retry::No => false,
                    Retry::Fresh => true,
                    Retry::Auth => self.auth.invalidate(&prepared).await,
                };
            if !again {
                return Err(err);
            }
            tried = Some(prepared);
        }
    }
}

#[async_trait]
impl McpTransport for RmcpTransport {
    async fn discover(&self, timeout: Duration) -> Result<ServerInfo, McpError> {
        self.run(Op::Read, timeout, |conn| async move {
            let info = conn.peer().peer_info().ok_or(ServiceError::UnexpectedResponse)?;
            let version = &info.protocol_version;
            Ok(ServerInfo {
                era: if version.has_initialize() { Era::Legacy } else { Era::Modern },
                protocol_version: version.to_string(),
                name: info.server_info.as_ref().map(|i| i.name.chars().take(128).collect()),
                version: info.server_info.as_ref().map(|i| i.version.chars().take(64).collect()),
            })
        })
        .await
    }

    async fn list_tools(&self, timeout: Duration) -> Result<Listing, McpError> {
        self.run(Op::Read, timeout, |conn| async move {
            let mut tools = Vec::new();
            let mut ttl: Option<u64> = None;
            let mut cursor: Option<String> = None;
            for _ in 0..MAX_LIST_PAGES {
                let page = conn
                    .peer()
                    .list_tools(Some(PaginatedRequestParams::default().with_cursor(cursor.take())))
                    .await?;
                if let Some(t) = page.ttl_ms {
                    ttl = Some(ttl.map_or(t, |old| old.min(t)));
                }
                tools.extend(page.tools.into_iter().map(remote_tool));
                match page.next_cursor {
                    Some(next) => cursor = Some(next),
                    None => {
                        return Ok(Ok(Listing {
                            tools,
                            ttl: ttl.map(Duration::from_millis),
                        }))
                    }
                }
            }
            Ok(Err(McpError::NotSent(format!(
                "the server's tool list did not end after {MAX_LIST_PAGES} pages"
            ))))
        })
        .await?
    }

    async fn call_tool(
        &self,
        name: &str,
        args: &serde_json::Map<String, Value>,
        timeout: Duration,
    ) -> Result<CallOutcome, McpError> {
        let name = name.to_owned();
        let started = std::time::Instant::now();
        let outcome = self.call_tool_unrecorded(&name, args, timeout).await;
        // Recorded here, not where the request is sent: rmcp sends from tasks of its own.
        let sent = serde_json::json!({ "method": "tools/call", "params": { "name": name, "arguments": args } }).to_string();
        let (got, failed) = match &outcome {
            Ok(CallOutcome::Complete(r)) => (Some(r.record_text()), None),
            Ok(CallOutcome::InputRequired) => (Some("input_required".to_string()), None),
            Err(e) => (None, Some(e.to_string())),
        };
        cedar_egress::record(
            "MCP server",
            "POST",
            &self.url,
            Some(&sent),
            match &failed {
                Some(why) => Err(why.as_str()),
                None => Ok(got.as_deref()),
            },
            started.elapsed(),
        );
        outcome
    }
}

impl RmcpTransport {
    async fn call_tool_unrecorded(
        &self,
        name: &str,
        args: &serde_json::Map<String, Value>,
        timeout: Duration,
    ) -> Result<CallOutcome, McpError> {
        let name = name.to_owned();
        self.run(Op::Call, timeout, |conn| {
            let params = CallToolRequestParams::new(name.clone()).with_arguments(args.clone());
            async move {
                Ok(match conn.peer().call_tool_once(params).await? {
                    CallToolResponse::Complete(r) => Ok(CallOutcome::Complete(remote_result(r))),
                    CallToolResponse::InputRequired(_) => Ok(CallOutcome::InputRequired),
                    _ => Err(McpError::Rpc {
                        code: -32601,
                        message: "the server answered with a task, which cedar does not support"
                            .into(),
                    }),
                })
            }
        })
        .await?
    }
}

fn remote_tool(t: rmcp::model::Tool) -> RemoteTool {
    RemoteTool {
        name: t.name.into_owned(),
        title: t.title,
        description: t.description.map(|d| d.into_owned()).unwrap_or_default(),
        input_schema: Value::Object((*t.input_schema).clone()),
        output_schema: t.output_schema.map(|s| Value::Object((*s).clone())),
        annotations: t.annotations.map(|a| Annotations {
            title: a.title,
            read_only: a.read_only_hint,
            destructive: a.destructive_hint,
            idempotent: a.idempotent_hint,
            open_world: a.open_world_hint,
        }),
    }
}

/// The size of base64 `data` once decoded.
fn decoded_len(data: &str) -> usize {
    let data = data.trim_end_matches('=');
    data.len() * 3 / 4
}

fn remote_result(r: CallToolResult) -> RemoteResult {
    let content = r
        .content
        .into_iter()
        .map(|block| match block {
            ContentBlock::Text(t) => Block::Text(t.text),
            ContentBlock::Image(i) => Block::Image { mime: i.mime_type, data: i.data },
            ContentBlock::Audio(a) => Block::Audio { bytes: decoded_len(&a.data), mime: a.mime_type },
            ContentBlock::Resource(r) => match r.resource {
                ResourceContents::TextResourceContents { uri, text, .. } => {
                    Block::ResourceText { uri, text }
                }
                ResourceContents::BlobResourceContents { uri, mime_type, blob, .. } => {
                    Block::ResourceBlob { uri, mime: mime_type, bytes: decoded_len(&blob) }
                }
                _ => Block::Text("[resource of a kind cedar doesn't read omitted]".into()),
            },
            ContentBlock::ResourceLink(l) => Block::Link { uri: l.uri },
            _ => Block::Text("[content of a kind cedar doesn't read omitted]".into()),
        })
        .collect();
    RemoteResult {
        content,
        structured: r.structured_content.filter(|v| !v.is_null()),
        is_error: r.is_error.unwrap_or(false),
    }
}

/// The first error of type `T` in `e`'s chain of sources, `e` included.
fn find<'a, T: std::error::Error + 'static>(
    e: &'a (dyn std::error::Error + 'static),
) -> Option<&'a T> {
    let mut current = Some(e);
    while let Some(c) = current {
        if let Some(found) = c.downcast_ref::<T>() {
            return Some(found);
        }
        current = c.source();
    }
    None
}

/// Whether connecting was refused for a scope the token lacks. rmcp gives the transport's error
/// as no `source`, so it is looked for as rmcp's `is_authorization_required` does.
fn short_of_scope(e: &ClientInitializeError) -> bool {
    match e {
        ClientInitializeError::TransportError { error, .. } => find::<InsufficientScopeError>(error).is_some(),
        ClientInitializeError::LegacyFallbackFailed { discover, fallback } => {
            short_of_scope(discover) || short_of_scope(fallback)
        }
        _ => false,
    }
}

/// A failure to connect. A refusal of the credentials may be tried once more with new ones;
/// anything else is left to the next request. Without the scope to connect, nothing of the
/// server can be used: that is a refusal too.
fn classify_connect(e: &ClientInitializeError) -> (McpError, Retry) {
    if e.is_authorization_required() || short_of_scope(e) {
        return (McpError::Unauthorized, Retry::Auth);
    }
    (McpError::NotSent(format!("could not connect: {e}")), Retry::No)
}

/// A failed request, by what cedar may do next: on a read, every failure leaves nothing done;
/// on a `tools/call`, only what certainly did not reach the server is `NotSent`.
fn classify(e: &ServiceError, op: Op) -> (McpError, Retry) {
    let lost = |why: String| match op {
        Op::Read => (McpError::NotSent(why), Retry::No),
        Op::Call => (McpError::Lost(why), Retry::No),
    };
    match e {
        ServiceError::McpError(err) => (
            McpError::Rpc {
                code: err.code.0,
                message: err.message.to_string(),
            },
            Retry::No,
        ),
        ServiceError::TransportSend(t) => {
            let Some(http) = find::<StreamableHttpError<CedarHttpError>>(t.error.as_ref()) else {
                return lost(e.to_string());
            };
            match http {
                StreamableHttpError::AuthRequired(_) => (McpError::Unauthorized, Retry::Auth),
                // Only a call is refused alone: a listing refused leaves nothing of the server.
                StreamableHttpError::InsufficientScope(short) => match op {
                    Op::Call => (McpError::InsufficientScope(short.get_required_scope().map(str::to_owned)), Retry::No),
                    Op::Read => (McpError::Unauthorized, Retry::Auth),
                },
                StreamableHttpError::SessionExpired => (
                    McpError::NotSent("the server forgot the session".into()),
                    Retry::Fresh,
                ),
                StreamableHttpError::HttpStatus(s) => {
                    let why = format!("the server answered HTTP {}", s.status);
                    match (op, s.status) {
                        (Op::Read, _) | (Op::Call, 429 | 503) => (McpError::NotSent(why), Retry::No),
                        // 502 included: a proxy may have passed the request on before it lost
                        // the answer.
                        (Op::Call, _) => (McpError::Lost(why), Retry::No),
                    }
                }
                StreamableHttpError::Client(c) if c.not_sent() => (McpError::NotSent(c.to_string()), Retry::Fresh),
                StreamableHttpError::UnexpectedServerResponse(why) => {
                    // A 4xx other than the ones above: the server refused the request.
                    (McpError::NotSent(why.to_string()), Retry::No)
                }
                other => lost(other.to_string()),
            }
        }
        other => lost(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_lengths_are_decoded_sizes() {
        assert_eq!(decoded_len("aGVsbG8="), 5);
        assert_eq!(decoded_len("aGVsbG8h"), 6);
        assert_eq!(decoded_len(""), 0);
    }
}
