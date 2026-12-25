//! Tools from remote MCP servers: a Google account's (Gmail, Calendar) and those an admin added
//! (see `crate::mcp::registry`). Like `web_search` they run in the cedar process: the tokens stay
//! here, and the sandbox has no network.
//!
//! A server's tools are discovered the first time a run starts after cedar does, not at startup,
//! so an unreachable server delays nothing and is retried by the next run.

use super::{truncate_output, Effects, Tool, ToolContext, ToolOutput};
use crate::config::McpServerConfig;
use crate::mcp::{
    acl, Approvals, CallOutcome, GoogleAuth, GoogleOAuth, McpError, McpTransport, RemoteTool,
    RmcpTransport, ServerRuntime, MSG_BREAKER_OPEN, MSG_DEFINITION_CHANGED, MSG_INPUT_REQUIRED,
    MSG_LOST, MSG_SERVER_GONE,
};
use anyhow::{bail, Result};
use async_trait::async_trait;
use serde_json::Value;
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::sync::OnceCell;

/// One MCP server and, once discovered, the tools it offers that the configuration allows.
pub struct McpServer {
    prefix: String,
    allowed: Vec<String>,
    transport: Arc<dyn McpTransport>,
    tools: OnceCell<Vec<McpTool>>,
}

impl McpServer {
    pub fn new(cfg: &McpServerConfig, auth: Arc<GoogleOAuth>) -> Result<Self> {
        Ok(Self {
            prefix: cfg.prefix.clone(),
            allowed: cfg.tools.clone(),
            transport: Arc::new(RmcpTransport::new(
                cfg.url.as_str(),
                crate::mcp::google_mcp_client()?,
                Arc::new(GoogleAuth(auth)),
            )),
            tools: OnceCell::new(),
        })
    }

    pub fn prefix(&self) -> &str {
        &self.prefix
    }

    /// Discover the server's tools unless that already succeeded. A failure is returned and
    /// leaves the server undiscovered, so the next call tries again.
    pub async fn connect(&self, timeout: Duration) -> Result<()> {
        self.tools
            .get_or_try_init(|| async {
                let listed = self.transport.list_tools(timeout).await?;
                let tools = self.select(listed.tools);
                tracing::info!(
                    server = %self.prefix,
                    tools = ?tools.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
                    "MCP tools discovered"
                );
                Ok::<_, anyhow::Error>(tools)
            })
            .await
            .map(|_| ())
    }

    /// The tools discovered so far (none before a successful [`Self::connect`]).
    pub fn tools(&self) -> &[McpTool] {
        self.tools.get().map(Vec::as_slice).unwrap_or_default()
    }

    /// The listed tools the configuration allows, in the server's order, as cedar tools.
    fn select(&self, listed: Vec<RemoteTool>) -> Vec<McpTool> {
        let all = self.allowed.iter().any(|t| t == "*");
        for name in &self.allowed {
            if name != "*" && !listed.iter().any(|t| &t.name == name) {
                tracing::warn!(server = %self.prefix, tool = %name, "allowed MCP tool is not offered by the server");
            }
        }
        listed
            .into_iter()
            .filter(|t| all || self.allowed.contains(&t.name))
            .map(|t| McpTool::for_account(&self.prefix, t, self.transport.clone()))
            .collect()
    }
}

/// Where an MCP tool comes from, for what differs: its name, group, effects and checks.
pub enum Origin {
    /// One of the servers of a Google account (`GOOGLE_BACKEND=mcp`).
    Account { prefix: String },
    /// A server an admin added.
    Server(ServerOrigin),
}

/// What cedar knows of a tool of a server an admin added, beyond what the model sees.
pub struct ServerOrigin {
    pub server_id: String,
    pub label: String,
    pub remote_name: String,
    /// What the user is shown: the annotations' title, the tool's, or its name made readable.
    pub title: String,
    /// The definition the admin approved, which is the one offered.
    pub sha: String,
    pub effects: Effects,
    pub approvals: Approvals,
    pub runtime: Weak<ServerRuntime>,
}

/// One remote tool, offered to the model under a name of cedar's.
pub struct McpTool {
    name: String,
    remote_name: String,
    description: String,
    schema: Value,
    origin: Origin,
    transport: Arc<dyn McpTransport>,
}

impl McpTool {
    /// A tool of an account's server, offered as `<prefix>_<name>`. A schema cedar can't take is
    /// replaced by an empty one, as it always was.
    fn for_account(prefix: &str, tool: RemoteTool, transport: Arc<dyn McpTransport>) -> Self {
        let schema = acl::input_schema(&tool.input_schema).unwrap_or_else(|why| {
            tracing::warn!(server = %prefix, tool = %tool.name, why, "MCP tool schema replaced by an empty one");
            serde_json::json!({ "type": "object", "properties": {} })
        });
        Self {
            name: acl::account_tool_name(prefix, &tool.name),
            description: acl::description(&tool.description),
            remote_name: tool.name,
            schema,
            origin: Origin::Account { prefix: prefix.to_string() },
            transport,
        }
    }

    /// A tool of a server an admin added, as `crate::mcp::registry` built it.
    pub fn for_server(
        name: String,
        description: String,
        schema: Value,
        origin: ServerOrigin,
        transport: Arc<dyn McpTransport>,
    ) -> Self {
        Self { name, remote_name: origin.remote_name.clone(), description, schema, origin: Origin::Server(origin), transport }
    }

    /// Where the tool comes from.
    pub fn origin(&self) -> &Origin {
        &self.origin
    }

    /// Write a result too long for the model to the sandbox, and say where; outside a run, or
    /// when that fails, the result is cut.
    async fn offload(&self, ctx: &ToolContext, full: &str, structured: Option<&Value>) -> String {
        use crate::mcp::budget::{offload_note, offloaded, OFFLOAD_DIR};
        let stem = format!("{OFFLOAD_DIR}/{}-{}", self.name, uuid::Uuid::now_v7());
        let path = format!("{stem}.txt");
        let written = async {
            ctx.sandbox.write_file(&path, full.as_bytes()).await?;
            let json = match structured {
                Some(v) => {
                    let p = format!("{stem}.json");
                    ctx.sandbox.write_file(&p, serde_json::to_string(v)?.as_bytes()).await?;
                    Some((p, v))
                }
                None => None,
            };
            Ok::<_, anyhow::Error>(json)
        }
        .await;
        match written {
            Ok(json) => {
                let note = offload_note(full.len(), &path, json.as_ref().map(|(p, v)| (p.as_str(), *v)));
                offloaded(full, ctx.max_output, &note)
            }
            Err(e) => {
                if e.to_string() == crate::polls::NO_SANDBOX {
                    tracing::debug!(tool = %self.name, "no sandbox to put a long MCP result in; cut");
                } else {
                    tracing::warn!(tool = %self.name, error = %format!("{e:#}"), "could not put a long MCP result in the sandbox; cut");
                }
                truncate_output(full, ctx.max_output)
            }
        }
    }

    pub fn mcp_origin(&self) -> Option<&ServerOrigin> {
        match &self.origin {
            Origin::Server(o) => Some(o),
            Origin::Account { .. } => None,
        }
    }

    async fn call_remote(&self, ctx: &ToolContext, args: &serde_json::Map<String, Value>) -> Result<CallOutcome, McpError> {
        let Origin::Server(o) = &self.origin else {
            return self.transport.call_tool(&self.remote_name, args, ctx.timeout).await;
        };
        let Some(runtime) = o.runtime.upgrade() else {
            return Err(McpError::NotSent(MSG_SERVER_GONE.into()));
        };
        // I1 when the call is made: the definition the run was given is still the approved one.
        if !runtime.offers(&o.remote_name, &o.sha) {
            return Err(McpError::NotSent(MSG_DEFINITION_CHANGED.into()));
        }
        if !runtime.health.allow() {
            return Err(McpError::NotSent(MSG_BREAKER_OPEN.into()));
        }
        let _permit = match runtime.health.permit(ctx.timeout).await {
            Ok(p) => p,
            Err(e) => {
                // A request let through by a half-open breaker that never went frees its turn.
                runtime.health.record(Err(&e));
                return Err(e);
            }
        };
        let outcome = self.transport.call_tool(&self.remote_name, args, ctx.timeout).await;
        runtime.health.record(outcome.as_ref().map(|_| ()));
        match &outcome {
            Ok(_) | Err(McpError::Rpc { .. }) => runtime.answered(),
            Err(McpError::Unauthorized) => runtime.refused(),
            _ => {}
        }
        if let Err(McpError::Rpc { code: -32602, message }) = &outcome {
            let m = message.to_ascii_lowercase();
            if m.contains("unknown tool") || m.contains("not found") {
                runtime.invalidate();
            }
        }
        outcome
    }
}

#[async_trait]
impl Tool for McpTool {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn schema(&self) -> Value {
        self.schema.clone()
    }

    fn effects(&self) -> Effects {
        match &self.origin {
            Origin::Server(o) => o.effects,
            Origin::Account { .. } => {
                if super::writes(&self.name) {
                    Effects::UNKNOWN_WRITE
                } else {
                    Effects::Read
                }
            }
        }
    }

    fn mcp(&self) -> Option<&ServerOrigin> {
        self.mcp_origin()
    }

    async fn call(&self, ctx: &ToolContext, input: &Value) -> Result<String> {
        self.call_output(ctx, input).await.map(|o| o.text)
    }

    async fn call_output(&self, ctx: &ToolContext, input: &Value) -> Result<ToolOutput> {
        let args = input.as_object().cloned().unwrap_or_default();
        match self.call_remote(ctx, &args).await {
            Ok(CallOutcome::Complete(r)) => {
                let structured = r.structured.clone();
                // Whole, so a result too long for the model can be put in the sandbox.
                let mut shaped = acl::shape(r, ctx.reads_images, ctx.max_image_side, usize::MAX);
                if shaped.is_error {
                    let text = truncate_output(&shaped.output.text, ctx.max_output);
                    bail!("{}", if text.is_empty() { "the tool failed" } else { &text });
                }
                if shaped.output.text.len() > ctx.max_output {
                    shaped.output.text = self.offload(ctx, &shaped.output.text, structured.as_ref()).await;
                }
                Ok(shaped.output)
            }
            Ok(CallOutcome::InputRequired) => bail!(MSG_INPUT_REQUIRED),
            Err(e @ McpError::Lost(_)) => Err(anyhow::Error::new(e).context(MSG_LOST)),
            Err(McpError::NotSent(m)) if self.mcp_origin().is_some() && is_cedar_message(&m) => bail!("{m}"),
            Err(e) => Err(anyhow::Error::new(e).context(format!("MCP tools/call {}", self.remote_name))),
        }
    }
}

/// Whether a refusal is cedar's own (said as is to the model), not the server's.
fn is_cedar_message(m: &str) -> bool {
    [MSG_SERVER_GONE, MSG_DEFINITION_CHANGED, MSG_BREAKER_OPEN, crate::mcp::MSG_BUSY].contains(&m)
}
