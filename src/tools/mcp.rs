//! Tools from remote MCP servers (Gmail, Calendar). Like `web_search` they run in the cedar
//! process: the OAuth tokens stay here, and the sandbox has no network.
//!
//! A server's tools are discovered the first time a run starts after cedar does, not at startup,
//! so an unreachable server delays nothing and is retried by the next run.

use super::{Tool, ToolContext, ToolOutput};
use crate::config::McpServerConfig;
use crate::mcp::{
    acl, CallOutcome, GoogleAuth, GoogleOAuth, McpError, McpTransport, RemoteTool, RmcpTransport,
    MSG_INPUT_REQUIRED, MSG_LOST,
};
use anyhow::{bail, Result};
use async_trait::async_trait;
use serde_json::Value;
use std::sync::Arc;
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

    /// Where the tool comes from.
    pub fn origin(&self) -> &Origin {
        &self.origin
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

    async fn call(&self, ctx: &ToolContext, input: &Value) -> Result<String> {
        self.call_output(ctx, input).await.map(|o| o.text)
    }

    async fn call_output(&self, ctx: &ToolContext, input: &Value) -> Result<ToolOutput> {
        let args = input.as_object().cloned().unwrap_or_default();
        match self.transport.call_tool(&self.remote_name, &args, ctx.timeout).await {
            Ok(CallOutcome::Complete(r)) => {
                let shaped = acl::shape(r, ctx.reads_images, ctx.max_image_side, ctx.max_output);
                if shaped.is_error {
                    let text = shaped.output.text;
                    bail!("{}", if text.is_empty() { "the tool failed" } else { &text });
                }
                Ok(shaped.output)
            }
            Ok(CallOutcome::InputRequired) => bail!(MSG_INPUT_REQUIRED),
            Err(e @ McpError::Lost(_)) => Err(anyhow::Error::new(e).context(MSG_LOST)),
            Err(e) => Err(anyhow::Error::new(e).context(format!("MCP tools/call {}", self.remote_name))),
        }
    }
}
