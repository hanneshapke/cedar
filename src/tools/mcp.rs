//! Tools from remote MCP servers: a Google account's (Gmail, Calendar), a Slack account's and those an admin added
//! (see `crate::mcp::registry`). Like `web_search` they run in the cedar process: the tokens stay
//! here, and the sandbox has no network.
//!
//! A server's tools are discovered the first time a run starts after cedar does, not at startup,
//! so an unreachable server delays nothing and is retried by the next run.

use super::accounts::GoogleAccounts;
use super::google_mcp::{self, Adapter};
use super::{slack, truncate_output, Effects, Tool, ToolContext, ToolOutput};
use crate::config::{McpServerConfig, SlackMcpConfig};
use crate::mcp::{
    acl, Approvals, Block, CallOutcome, GoogleAuth, GoogleOAuth, McpAuth, McpError, McpTransport, RemoteResult, RemoteTool,
    RmcpTransport, ServerRuntime, MSG_BREAKER_OPEN, MSG_DEFINITION_CHANGED, MSG_INPUT_REQUIRED,
    MSG_LOST, MSG_SERVER_GONE,
};
use anyhow::{bail, Context, Result};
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
    /// With several Google accounts: the server signed in to with each, the first being `transport`.
    accounts: Option<PerAccount>,
    tools: OnceCell<Vec<McpTool>>,
}

/// The same server signed in to with each of someone's Google accounts, in their order.
#[derive(Clone)]
struct PerAccount {
    accounts: Arc<GoogleAccounts>,
    transports: Arc<[Arc<dyn McpTransport>]>,
}

impl McpServer {
    pub fn new(cfg: &McpServerConfig, auth: Arc<GoogleOAuth>) -> Result<Self> {
        Ok(Self {
            prefix: cfg.prefix.clone(),
            allowed: cfg.tools.clone(),
            transport: google_transport(&cfg.url, auth)?,
            accounts: None,
            tools: OnceCell::new(),
        })
    }

    /// One of Google's servers for several `accounts`, each with its sign-in in `auths`. It offers
    /// each tool once, with the account to use as an input.
    pub fn for_accounts(cfg: &McpServerConfig, accounts: Arc<GoogleAccounts>, auths: &[Arc<GoogleOAuth>]) -> Result<Self> {
        let transports = auths.iter().map(|auth| google_transport(&cfg.url, auth.clone())).collect::<Result<Vec<_>>>()?;
        let mut server = Self::new(cfg, auths[0].clone())?;
        server.transport = transports[0].clone();
        server.accounts = Some(PerAccount { accounts, transports: transports.into() });
        Ok(server)
    }

    /// Slack's server, acting for the account `auth` signs in.
    pub fn slack(cfg: &SlackMcpConfig, auth: Arc<dyn McpAuth>) -> Result<Self> {
        Ok(Self {
            prefix: slack::PREFIX.into(),
            allowed: cfg.tools.iter().map(|t| local_name(slack::PREFIX, t).to_string()).collect(),
            transport: Arc::new(RmcpTransport::new(cfg.url.as_str(), crate::mcp::account_mcp_client()?, auth)),
            accounts: None,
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
                let mut listed = self.transport.list_tools(timeout).await;
                // The tools are the same for each account: one whose sign-in lapsed doesn't take
                // them from the others.
                for transport in self.accounts.iter().flat_map(|a| a.transports.iter().skip(1)) {
                    if listed.is_err() {
                        listed = transport.list_tools(timeout).await;
                    }
                }
                let mut tools = self.select(listed?.tools);
                for tool in &mut tools {
                    tool.accounts = self.accounts.clone();
                }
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

    /// The listed tools the configuration allows, in the server's order, as cedar tools: under
    /// cedar's names and with its inputs where cedar has the same tool over REST (see
    /// [`google_mcp`]), else as the server describes them. `*` gives each tool once.
    fn select(&self, listed: Vec<RemoteTool>) -> Vec<McpTool> {
        let all = self.allowed.iter().any(|t| t == "*");
        let allowed = |name: &str| self.allowed.iter().any(|t| t == name);
        let adapters: Vec<Adapter> = google_mcp::adapters(&self.prefix).collect();
        let names: Vec<String> = listed.iter().map(|t| t.name.clone()).collect();
        let mut tools = Vec::new();
        for tool in listed {
            for adapter in adapters.iter().filter(|a| a.remote == tool.name && (all || allowed(a.op()))) {
                tools.push(McpTool::for_account(&self.prefix, tool.clone(), Some(*adapter), self.transport.clone()));
            }
            // Named like one of cedar's, or, for `*`, answering one: offered already.
            let offered = adapters.iter().any(|a| a.op() == tool.name || (all && a.remote == tool.name));
            if !offered && (all || allowed(local_name(&self.prefix, &tool.name))) {
                tools.push(McpTool::for_account(&self.prefix, tool, None, self.transport.clone()));
            }
        }
        for name in self.allowed.iter().filter(|n| *n != "*") {
            if !tools.iter().any(|t| t.name == offered_name(&self.prefix, name)) {
                tracing::warn!(server = %self.prefix, tool = %name, offered = ?names, "allowed MCP tool is not offered by the server");
            }
        }
        tools
    }
}

/// Where an MCP tool comes from, for what differs: its name, group, effects and checks.
pub enum Origin {
    /// One of Google's servers, or Slack's, acting for an account.
    Account {
        prefix: String,
        effects: Effects,
        /// For a tool cedar also has over REST: how the server's differs.
        adapter: Option<Adapter>,
    },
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
    /// With several Google accounts, whose account a call can be for.
    accounts: Option<PerAccount>,
}

impl McpTool {
    /// A tool of an account's server, offered as `<prefix>_<name>`. A schema cedar can't take is
    /// replaced by an empty one, as it always was. With an `adapter` it is cedar's own tool, which
    /// the server only answers.
    fn for_account(prefix: &str, tool: RemoteTool, adapter: Option<Adapter>, transport: Arc<dyn McpTransport>) -> Self {
        // A tool only reads if the server says so and its name doesn't say otherwise.
        let effects = match acl::effects(None, tool.annotations.as_ref()) {
            Effects::Read if super::writes(&offered_name(prefix, &tool.name)) => Effects::UNKNOWN_WRITE,
            effects => effects,
        };
        if let Some((adapter, (description, schema))) = adapter.and_then(|a| Some((a, a.definition()?))) {
            return Self {
                name: acl::account_tool_name(prefix, adapter.op()),
                remote_name: tool.name,
                description: description.to_string(),
                schema,
                origin: Origin::Account { prefix: prefix.to_string(), effects, adapter: Some(adapter) },
                transport,
                accounts: None,
            };
        }
        let schema = acl::input_schema(&tool.input_schema).unwrap_or_else(|why| {
            tracing::warn!(server = %prefix, tool = %tool.name, why, "MCP tool schema replaced by an empty one");
            serde_json::json!({ "type": "object", "properties": {} })
        });
        Self {
            name: offered_name(prefix, &tool.name),
            description: acl::description(&tool.description),
            remote_name: tool.name,
            schema,
            origin: Origin::Account { prefix: prefix.to_string(), effects, adapter },
            transport,
            accounts: None,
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
        Self { name, remote_name: origin.remote_name.clone(), description, schema, origin: Origin::Server(origin), transport, accounts: None }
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

    fn adapter(&self) -> Option<Adapter> {
        match &self.origin {
            Origin::Account { adapter, .. } => *adapter,
            Origin::Server(_) => None,
        }
    }

    /// `transport`: the account's, or the server's. `remote`: the server's tool to call, which for
    /// an account's may depend on the input.
    async fn call_remote(&self, transport: &dyn McpTransport, ctx: &ToolContext, remote: &str, args: &serde_json::Map<String, Value>) -> Result<CallOutcome, McpError> {
        let Origin::Server(o) = &self.origin else {
            return transport.call_tool(remote, args, ctx.timeout).await;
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
        let outcome = transport.call_tool(&self.remote_name, args, ctx.timeout).await;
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
        match &self.accounts {
            Some(a) => a.accounts.schema(self.schema.clone()),
            None => self.schema.clone(),
        }
    }

    fn effects(&self) -> Effects {
        match &self.origin {
            Origin::Server(o) => o.effects,
            Origin::Account { effects, .. } => *effects,
        }
    }

    fn pollable(&self) -> bool {
        self.adapter().is_some_and(|a| a.pollable()) && !self.effects().is_write()
    }

    fn mcp(&self) -> Option<&ServerOrigin> {
        self.mcp_origin()
    }

    async fn call(&self, ctx: &ToolContext, input: &Value) -> Result<String> {
        self.call_output(ctx, input).await.map(|o| o.text)
    }

    async fn call_output(&self, ctx: &ToolContext, input: &Value) -> Result<ToolOutput> {
        let Some(a) = &self.accounts else {
            return self.call_through(self.transport.as_ref(), ctx, input).await;
        };
        let (at, input) = a.accounts.pick(input, self.effects().is_write())?;
        self.call_through(a.transports[at].as_ref(), ctx, &input).await.with_context(|| a.accounts.context(at))
    }
}

impl McpTool {
    async fn call_through(&self, transport: &dyn McpTransport, ctx: &ToolContext, input: &Value) -> Result<ToolOutput> {
        let adapter = self.adapter();
        let (zone, now) = (ctx.timezone.as_deref(), chrono::Utc::now());
        let (remote, args) = match adapter {
            Some(a) => a.request(input, zone, now)?,
            None => (self.remote_name.as_str(), input.as_object().cloned().unwrap_or_default()),
        };
        match self.call_remote(transport, ctx, remote, &args).await {
            Ok(CallOutcome::Complete(mut r)) => {
                if let (Some(a), false) = (adapter, r.is_error) {
                    // An answer that isn't JSON goes to the model as it is.
                    if let Some(answer) = json_of(&r) {
                        let out = a.reply(input, &answer, zone, now, ctx.max_output)?;
                        r.content = vec![Block::Text(out.to_string())];
                        r.structured = None;
                    }
                }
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
            Err(e) => {
                match &self.origin {
                    Origin::Account { prefix, .. } if prefix == slack::PREFIX => Err(slack_error(e, remote)),
                    Origin::Account { prefix, .. } => Err(google_error(e, prefix, prefix, remote)),
                    Origin::Server(_) => Err(anyhow::Error::new(e).context(format!("MCP tools/call {remote}"))),
                }
            }
        }
    }
}

/// A remote tool's name as the settings give it: Slack's start with `slack_` already.
fn local_name<'a>(prefix: &str, remote: &'a str) -> &'a str {
    match prefix {
        slack::PREFIX => remote.strip_prefix("slack_").unwrap_or(remote),
        _ => remote,
    }
}

/// The name a tool of an account's server is offered under. A person's own Slack is told apart
/// from the Slack app's bot, which has a `slack_send_message` too, and the two post as someone else.
fn offered_name(prefix: &str, remote: &str) -> String {
    let local = local_name(prefix, remote);
    match prefix {
        slack::PREFIX => acl::account_tool_name(slack::AS_USER, local),
        _ => acl::account_tool_name(prefix, local),
    }
}

/// Why a call to Slack's server failed, with what to do about it where cedar knows.
fn slack_error(e: McpError, remote: &str) -> anyhow::Error {
    let hint = match &e {
        McpError::Unauthorized => Some(
            "Slack refused the sign-in of the user's own Slack account; tell them to reconnect it \
             under Settings → Tools",
        ),
        McpError::InsufficientScope(_) => Some(
            "the user's own Slack account didn't grant this; tell them to reconnect it under \
             Settings → Tools to grant the current permissions",
        ),
        _ => None,
    };
    let e = anyhow::Error::new(e).context(format!("MCP tools/call {remote}"));
    match hint {
        Some(hint) => e.context(hint),
        None => e,
    }
}

/// What to do about one of Google's servers refusing the account's token: nearly always the Cloud
/// project isn't set up for MCP, as one made for the REST APIs isn't.
/// `service`: whose server it is; `backend`: the service whose tool called it.
fn refused_hint(service: &str, backend: &str) -> String {
    format!(
        "Google refused cedar's sign-in to its MCP server. Tell the user to enable \
         {service}mcp.googleapis.com in their Google Cloud project, select \"Use this client for an \
         AI-powered agent\" on its OAuth client, and reconnect Google under Settings → MCP servers; \
         {}_BACKEND=api on the server goes back to Google's REST API for now",
        backend.to_ascii_uppercase()
    )
}

/// Why a call to one of Google's servers failed, with what to do about it where cedar knows.
fn google_error(e: McpError, service: &str, backend: &str, remote: &str) -> anyhow::Error {
    let hint = match &e {
        McpError::Unauthorized => Some(refused_hint(service, backend)),
        McpError::InsufficientScope(_) => Some(
            "the connected Google account didn't grant this; tell the user to reconnect it under \
             Settings → MCP servers to grant the current scopes"
                .to_string(),
        ),
        _ => None,
    };
    let e = anyhow::Error::new(e).context(format!("MCP tools/call {remote}"));
    match hint {
        Some(hint) => e.context(hint),
        None => e,
    }
}

fn google_transport(url: &str, auth: Arc<GoogleOAuth>) -> Result<Arc<dyn McpTransport>> {
    Ok(Arc::new(RmcpTransport::new(url, crate::mcp::account_mcp_client()?, Arc::new(GoogleAuth(auth)))))
}

/// One of Google's servers for a tool that cedar runs itself, with several calls to it.
pub(super) struct GoogleServer {
    service: &'static str,
    backend: &'static str,
    transport: Arc<dyn McpTransport>,
}

impl GoogleServer {
    pub fn new(service: &'static str, backend: &'static str, url: &str, auth: Arc<GoogleOAuth>) -> Result<Self> {
        Ok(Self { service, backend, transport: google_transport(url, auth)? })
    }

    /// Call the server's tool `remote` and return the JSON object it answers with.
    pub async fn call(&self, remote: &str, args: Value, timeout: Duration) -> Result<Value> {
        let Value::Object(args) = args else { bail!("arguments must be an object") };
        let r = match self.transport.call_tool(remote, &args, timeout).await {
            Ok(CallOutcome::Complete(r)) => r,
            Ok(CallOutcome::InputRequired) => bail!(MSG_INPUT_REQUIRED),
            Err(e) => return Err(google_error(e, self.service, self.backend, remote)),
        };
        if r.is_error {
            let said: Vec<&str> = r
                .content
                .iter()
                .filter_map(|b| match b {
                    Block::Text(t) => Some(t.as_str()),
                    _ => None,
                })
                .collect();
            bail!("Google {}: {}", self.service, said.join("\n"));
        }
        json_of(&r).ok_or_else(|| anyhow::anyhow!("Google {}: {remote} did not answer with JSON", self.service))
    }
}

/// A result as the JSON object it is, structured or as text.
fn json_of(r: &RemoteResult) -> Option<Value> {
    r.structured
        .clone()
        .or_else(|| match r.content.as_slice() {
            [Block::Text(t)] => serde_json::from_str(t).ok(),
            _ => None,
        })
        .filter(Value::is_object)
}

/// Whether a refusal is cedar's own (said as is to the model), not the server's.
fn is_cedar_message(m: &str) -> bool {
    [MSG_SERVER_GONE, MSG_DEFINITION_CHANGED, MSG_BREAKER_OPEN, crate::mcp::MSG_BUSY].contains(&m)
}
