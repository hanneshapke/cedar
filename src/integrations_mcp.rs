//! What admins do with MCP servers (`/v1/admin/mcp*`), and the tools of a run with them. A child
//! module of `integrations`, for its private fields.

use super::{Integrations, MAX_PENDING_STATES, OAUTH_STATE_TTL};
use crate::error::AppError;
use crate::mcp::oauth::{self, OAuthAuth, OAuthClient};
use crate::mcp::registry::{listed_tools, title_of};
use crate::mcp::{
    acl, review, validate, Annotations, McpAuth, McpError, McpServerRow, McpToolRow, McpTransport, ReviewChange,
    ReviewRefused, RmcpTransport, ServerInfo, StaticHeaders, MAX_SERVERS, MSG_FILE_SERVER, MSG_MCP_OFF,
    MAX_TOOLS_PER_SERVER, MSG_TOO_MANY_SERVERS, PROBE_TIMEOUT,
};
use crate::secrets;
use crate::store::now_ms;
use crate::tools::ToolSet;
use anyhow::Result;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// `PUT /v1/admin/mcp/{id}`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PutServer {
    pub label: String,
    pub url: String,
    /// Absent: keep the saved headers. Present: the complete set of headers. A `null` value keeps
    /// that header's saved value (it must exist); a string replaces it.
    #[serde(default, deserialize_with = "some")]
    pub headers: Option<BTreeMap<String, Option<String>>>,
    pub tools: Option<Vec<String>>,
    pub approvals: Option<String>,
    pub enabled: Option<bool>,
    /// Absent: the server signs in as before. `null`: it doesn't sign in with OAuth (its tokens are
    /// forgotten). An object: it signs in with OAuth as this client (see [`crate::mcp::oauth`]),
    /// once an admin has signed cedar in (`authorize`, then `callback`).
    #[serde(default, deserialize_with = "some")]
    pub oauth: Option<Option<OAuthSetting>>,
}

/// The OAuth client cedar signs in to a server with, as the admin registered it with the server's
/// authorization server.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OAuthSetting {
    pub client_id: String,
    /// For a confidential client; a public one has none and proves itself with PKCE alone. Left
    /// out, the saved secret is kept for the same client; `null`, there is none.
    #[serde(default, deserialize_with = "some")]
    pub client_secret: Option<Option<String>>,
    /// The authorization server the client is registered with (its issuer): required.
    pub issuer: Option<String>,
    /// What signing in asks for, names separated by spaces, in place of what the server names.
    /// Left out, the saved one is kept; `null`, cedar asks for what the server names.
    #[serde(default, deserialize_with = "some")]
    pub scope: Option<Option<String>>,
}

impl std::fmt::Debug for OAuthSetting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The secret is never printed.
        f.debug_struct("OAuthSetting")
            .field("client_id", &self.client_id)
            .field("client_secret", &self.client_secret.as_ref().map(|s| s.as_ref().map(|_| "…")))
            .field("issuer", &self.issuer)
            .field("scope", &self.scope)
            .finish()
    }
}

impl OAuthSetting {
    /// The client as it will be, and whether its secret is the saved one.
    fn client(&self, saved: Option<&OAuthClient>, allow_private: bool) -> Result<(OAuthClient, bool), AppError> {
        let fine = |s: &str| !s.trim().is_empty() && s.len() <= 500 && !s.chars().any(char::is_control);
        if !fine(&self.client_id) {
            return Err(bad("oauth.client_id must be 1 to 500 characters, without control characters"));
        }
        let id = self.client_id.trim().to_string();
        let issuer = match self.issuer.as_deref().filter(|i| fine(i)) {
            Some(i) => oauth::issuer(i.trim(), allow_private).map_err(bad)?,
            None => return Err(bad("oauth.issuer must be the address of the authorization server the client is registered with")),
        };
        let scope = match &self.scope {
            Some(given) => oauth::scope(given.as_deref().unwrap_or_default()).map_err(bad)?,
            None => saved.and_then(|c| c.scope.clone()),
        };
        let (secret, kept) = match &self.client_secret {
            Some(Some(s)) if !fine(s) => {
                return Err(bad("oauth.client_secret must be 1 to 500 characters, without control characters"))
            }
            Some(given) => (given.clone(), false),
            None => match saved.filter(|c| c.id == id && c.secret.is_some()) {
                // A secret goes only to the authorization server it was given for, spelt the same.
                Some(c) if c.issuer != issuer => {
                    return Err(bad("the OAuth client's issuer changed; give the OAuth client secret again"))
                }
                Some(c) => (c.secret.clone(), true),
                None => (None, false),
            },
        };
        Ok((OAuthClient { id, secret, issuer, scope }, kept))
    }
}

fn some<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// `PATCH /v1/admin/mcp/{id}/tools/{remote}`: a field left out is unchanged, `null` clears it.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewTool {
    pub status: Option<String>,
    /// With `status: approved`: the `sha` of the definition the admin reviewed.
    pub sha: Option<String>,
    #[serde(default, deserialize_with = "some")]
    pub writes: Option<Option<bool>>,
    #[serde(default, deserialize_with = "some")]
    pub description: Option<Option<String>>,
}

/// One tool of `POST /v1/admin/mcp/{id}/tools/approve`: its remote name and the `sha` the review
/// showed.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApproveTool {
    pub name: String,
    pub sha: String,
}

/// `POST /v1/admin/mcp/probe`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProbeServer {
    pub url: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
}

/// How long a request waits for Google's MCP servers to list their tools.
const DISCOVERY_WAIT: Duration = Duration::from_secs(5);

fn bad(e: impl std::fmt::Display) -> AppError {
    AppError::BadRequest(e.to_string())
}

/// Why a server couldn't be reached or listed, as an admin's request is answered.
fn unprobed(e: McpError) -> AppError {
    bad(format!("{:#}", anyhow::Error::new(e)))
}

fn ms_to_json(ms: Option<i64>) -> Value {
    ms.map(|m| json!(crate::store::to_dt(m))).unwrap_or(Value::Null)
}

impl Integrations {
    pub fn mcp(&self) -> &crate::mcp::McpRegistry {
        &self.mcp
    }

    /// The tools of a run of `owner`: theirs, with the Google account's MCP servers discovered
    /// and the admin's MCP servers listed again where stale, waiting at most
    /// `run_discovery_budget(tool_timeout)`.
    pub async fn run_tools(&self, owner: &str, tool_timeout: Duration) -> Arc<ToolSet> {
        let base = self.tools_for(owner).await;
        // Picks up Google's MCP servers that weren't reachable (or not tried) before.
        base.connect_remote(tool_timeout).await;
        if self.cfg.mcp {
            self.mcp
                .refresh_all(self.store.clone(), crate::mcp::run_discovery_budget(tool_timeout), Arc::new(self.taken_names(&base)))
                .await;
        }
        Arc::new(base.with_mcp(&self.mcp.snapshot()))
    }

    /// [`Self::run_tools`] without waiting on any server: for the catalog, run creation and the
    /// outbox.
    pub async fn tools_now(&self, owner: &str) -> Arc<ToolSet> {
        Arc::new(self.tools_for(owner).await.with_mcp(&self.mcp.snapshot()))
    }

    /// [`Self::tools_now`] with Google's MCP servers discovered, for what needs their tools outside
    /// a run (a trigger's check, the outbox, the catalog): after a restart no run may have asked
    /// for them yet. Waits only until they answered once, and never long.
    pub async fn tools_ready(&self, owner: &str) -> Arc<ToolSet> {
        let tools = self.tools_now(owner).await;
        tools.connect_remote(self.cfg.tool_timeout.min(DISCOVERY_WAIT)).await;
        tools
    }

    /// What an MCP server's tool can't be named.
    fn taken_names(&self, base: &ToolSet) -> HashSet<String> {
        let mut taken = base.base_names();
        taken.insert("mcp_search".into());
        taken
    }

    /// Save the servers of `MCP_SERVERS_FILE` (see [`crate::config::parse_mcp_servers_file`]),
    /// and turn off those no longer in it.
    pub(super) async fn save_file_servers(&self) -> Result<()> {
        if !self.cfg.mcp {
            return Ok(());
        }
        let existing = self.store.mcp_servers().await?;
        for f in &self.cfg.mcp_file_servers {
            let old = existing.iter().find(|r| r.id == f.id);
            if old.is_some_and(|r| r.source != "file") {
                anyhow::bail!("MCP_SERVERS_FILE: {} is already a server added through the API; rename one", f.id);
            }
            let names: Vec<String> = f.headers.iter().map(|(k, _)| k.clone()).collect();
            let fingerprint = review::fingerprint(&f.url, &names, &f.tools);
            let moved = old.is_some_and(|o| o.fingerprint != fingerprint);
            let row = server_row(old, &f.id, &f.label, &f.url, names, f.tools.clone(), &f.approvals, f.enabled, "file", fingerprint);
            self.store.put_mcp_server(&row).await?;
            if moved {
                self.store.mcp_review_again(&f.id).await?;
            }
        }
        if existing.iter().filter(|r| r.source != "file").count() + self.cfg.mcp_file_servers.len() > MAX_SERVERS {
            anyhow::bail!("MCP_SERVERS_FILE: {MSG_TOO_MANY_SERVERS}");
        }
        for old in existing.iter().filter(|r| r.source == "file" && r.enabled) {
            if !self.cfg.mcp_file_servers.iter().any(|f| f.id == old.id) {
                let mut row = old.clone();
                row.enabled = false;
                row.last_error = Some("not in MCP_SERVERS_FILE any more".into());
                row.updated_at = now_ms();
                self.store.put_mcp_server(&row).await?;
            }
        }
        Ok(())
    }

    fn mcp_on(&self) -> Result<(), AppError> {
        if self.cfg.mcp {
            Ok(())
        } else {
            Err(AppError::Conflict(MSG_MCP_OFF.into()))
        }
    }

    async fn server_row(&self, id: &str) -> Result<McpServerRow, AppError> {
        self.store.mcp_server(id).await?.ok_or(AppError::NotFound("no such MCP server"))
    }

    /// Connect to a server and list its tools, with the credentials given: what it found, or why
    /// it couldn't.
    async fn probe(&self, url: &str, auth: Arc<dyn McpAuth>) -> Result<Result<(ServerInfo, crate::mcp::Listing), McpError>, AppError> {
        let transport = RmcpTransport::new(url, crate::mcp::http::mcp_http_client(self.cfg.mcp_allow_private)?, auth);
        Ok(async {
            let info = transport.discover(PROBE_TIMEOUT).await?;
            let listing = transport.list_tools(PROBE_TIMEOUT).await?;
            Ok::<_, McpError>((info, listing))
        }
        .await)
    }

    /// Every server, for `GET /v1/admin/mcp`.
    pub async fn mcp_servers_status(&self) -> Result<Value, AppError> {
        let mut servers = Vec::new();
        if self.cfg.mcp {
            for row in self.store.mcp_servers().await? {
                servers.push(self.server_json(&row).await?);
            }
        }
        Ok(json!({ "enabled": self.cfg.mcp, "allow_private": self.cfg.mcp_allow_private, "servers": servers }))
    }

    async fn server_json(&self, row: &McpServerRow) -> Result<Value, AppError> {
        let tools = self.store.mcp_tools(&row.id).await?;
        let count = |f: &dyn Fn(&McpToolRow) -> bool| tools.iter().filter(|t| f(t)).count();
        let mut headers = Vec::new();
        for name in &row.header_names {
            let last4 = match (&self.secrets, row.source.as_str()) {
                (_, "file") => self
                    .cfg
                    .mcp_file_servers
                    .iter()
                    .find(|f| f.id == row.id)
                    .and_then(|f| f.headers.iter().find(|(k, _)| k == name))
                    .map(|(_, v)| secrets::last4(v)),
                (Some(s), _) => s.meta(&secrets::mcp_header(&row.id, name)).await?.and_then(|m| m["last4"].as_str().map(str::to_string)),
                (None, _) => None,
            };
            headers.push(json!({ "name": name, "last4": last4 }));
        }
        let status = match self.mcp.get(&row.id) {
            Some(rt) => rt.status(),
            None if !row.enabled => "disabled",
            None => "unchecked",
        };
        Ok(json!({
            "id": row.id, "label": row.label, "url": row.url, "source": row.source, "enabled": row.enabled,
            "approvals": row.approvals, "tools": row.tool_filter, "headers": headers, "status": status,
            "era": row.era, "protocol_version": row.protocol_version, "server_name": row.server_name,
            "server_version": row.server_version, "last_checked_at": ms_to_json(row.last_checked_at),
            "last_error": row.last_error,
            "oauth": oauth::status(self.secrets.as_ref(), &row.id).await?,
            "counts": {
                "approved": count(&|t| t.offered()),
                "pending": count(&|t| t.status == review::Review::Pending),
                "changed": count(&|t| t.status == review::Review::Pending && t.approved_sha.is_some()),
                "blocked": count(&|t| t.status == review::Review::Blocked),
                "gone": count(&|t| t.status == review::Review::Gone),
                "problem": count(&|t| t.problem.is_some()),
            },
        }))
    }

    /// `POST /v1/admin/mcp/probe`: what a server would give, without saving anything.
    pub async fn probe_mcp_server(&self, body: ProbeServer) -> Result<Value, AppError> {
        self.mcp_on()?;
        let url = validate::url_public(&body.url, self.cfg.mcp_allow_private).await.map_err(bad)?;
        validate::header_count(body.headers.len()).map_err(bad)?;
        let mut headers = Vec::new();
        for (k, v) in &body.headers {
            let k = validate::header_name(k).map_err(bad)?;
            validate::header_value(&k, v).map_err(bad)?;
            headers.push((k, v.clone()));
        }
        let pairs = validate::headers(&headers).map_err(bad)?;
        let (info, listing) = self.probe(url.as_str(), Arc::new(StaticHeaders::new(pairs))).await?.map_err(unprobed)?;
        let tools: Vec<Value> = listing
            .tools
            .iter()
            .map(|t| {
                let def = review::definition(t);
                json!({ "name": t.name, "title": title_of(&def, &t.name), "description": acl::description(&t.description),
                        "effects": if acl::effects(None, t.annotations.as_ref()).is_write() { "write" } else { "read" },
                        "problem": acl::input_schema(&t.input_schema).err(),
                        "lint": review::lint(&def, &[]) })
            })
            .collect();
        Ok(json!({ "server": info, "tools": tools }))
    }

    /// `PUT /v1/admin/mcp/{id}`: add or change a server, after checking it answers.
    pub async fn set_mcp_server(&self, id: &str, body: PutServer) -> Result<Value, AppError> {
        self.mcp_on()?;
        validate::server_id(id).map_err(bad)?;
        let old = self.store.mcp_server(id).await?;
        if old.as_ref().is_some_and(|r| r.source == "file") {
            return Err(AppError::Conflict(MSG_FILE_SERVER.into()));
        }
        if old.is_none() && self.store.mcp_servers().await?.len() >= MAX_SERVERS {
            return Err(AppError::Conflict(MSG_TOO_MANY_SERVERS.into()));
        }
        let prefix = format!("{id}__");
        if self.tools.load().personal().iter().any(|t| crate::tools::Tool::name(*t).starts_with(&prefix)) {
            return Err(AppError::Conflict(format!(
                "a personal tool already has a name that starts with {id}__; pick another id"
            )));
        }
        validate::label(&body.label).map_err(bad)?;
        let url = validate::url_public(&body.url, self.cfg.mcp_allow_private).await.map_err(bad)?.to_string();
        // The headers as they will be: names and values (saved ones read back for the probe).
        let saved: Vec<String> = old.as_ref().map(|r| r.header_names.clone()).unwrap_or_default();
        let wanted: BTreeMap<String, Option<String>> = match &body.headers {
            Some(h) => h.clone(),
            None => saved.iter().map(|n| (n.clone(), None)).collect(),
        };
        validate::header_count(wanted.len()).map_err(bad)?;
        let mut headers: Vec<(String, String, bool)> = Vec::new();
        for (name, value) in &wanted {
            let name = validate::header_name(name).map_err(bad)?;
            match value {
                Some(v) => {
                    validate::header_value(&name, v).map_err(bad)?;
                    headers.push((name, v.clone(), true));
                }
                None => {
                    // A saved value goes only where it went before: re-pointing the URL must not
                    // hand it to another host.
                    if old.as_ref().is_some_and(|o| !same_origin(&o.url, &url)) {
                        return Err(bad(format!("the URL points to another host now; give the value of {name} again")));
                    }
                    let value = match (&self.secrets, saved.contains(&name)) {
                        (Some(s), true) => s.get(&secrets::mcp_header(id, &name)).await?,
                        _ => None,
                    };
                    let value = value.ok_or_else(|| bad(format!("no value is saved for the header {name}; give one")))?;
                    headers.push((name, value, false));
                }
            }
        }
        let tools = body
            .tools
            .clone()
            .or_else(|| old.as_ref().map(|r| r.tool_filter.clone()))
            .unwrap_or_else(|| vec!["*".into()]);
        validate::tool_filter(&tools).map_err(bad)?;
        let approvals = body
            .approvals
            .clone()
            .or_else(|| old.as_ref().map(|r| r.approvals.clone()))
            .unwrap_or_else(|| "writes".into());
        validate::approvals(&approvals).map_err(bad)?;
        // How cedar signs in to it: with OAuth as a client the admin registered, or not.
        let saved_client = match &self.secrets {
            Some(s) => oauth::saved_client(s, id).await?,
            None => None,
        };
        let (client, secret_kept) = match &body.oauth {
            None => (saved_client.clone(), saved_client.as_ref().is_some_and(|c| c.secret.is_some())),
            Some(None) => (None, false),
            Some(Some(setting)) => {
                let (client, kept) = setting.client(saved_client.as_ref(), self.cfg.mcp_allow_private)?;
                (Some(client), kept)
            }
        };
        // As a saved header: a client secret goes only where it went before.
        if secret_kept && old.as_ref().is_some_and(|o| !same_origin(&o.url, &url)) {
            return Err(bad("the URL points to another host now; give the OAuth client secret again"));
        }
        if client.is_some() && headers.iter().any(|(k, _, _)| k == "authorization") {
            return Err(bad("a server cedar signs in to with OAuth gets its Authorization header from the sign-in; remove that header"));
        }
        // Tokens are for one client at one authorization server, what it asked for, and one server:
        // another of any needs signing in again.
        let mut keep_tokens = match (&client, &saved_client) {
            (Some(c), Some(s)) => {
                c.id == s.id && c.issuer == s.issuer && c.scope == s.scope && old.as_ref().is_some_and(|o| o.url == url)
            }
            _ => false,
        };
        let any_secret = !headers.is_empty() || !saved.is_empty() || client.is_some() || saved_client.is_some();
        let secrets = if any_secret { Some(self.writable(false)?) } else { self.secrets.as_ref() };
        let enabled = body.enabled.or(old.as_ref().map(|r| r.enabled)).unwrap_or(true);
        let pairs: Vec<(String, String)> = headers.iter().map(|(k, v, _)| (k.clone(), v.clone())).collect();
        let extra = validate::headers(&pairs).map_err(bad)?;
        // A sign-in that ended can't list the tools; an admin signs in again, then they are listed.
        let signed_in = match secrets {
            Some(s) if keep_tokens => oauth::signed_in(s, id).await?,
            _ => false,
        };
        // With OAuth, to tell afterwards whether the authorization server refused a new secret.
        let mut signing_in: Option<Arc<OAuthAuth>> = None;
        let auth: Option<Arc<dyn McpAuth>> = match (&client, secrets) {
            (None, _) => Some(Arc::new(StaticHeaders::new(extra))),
            (Some(c), Some(s)) if signed_in => {
                let http = crate::mcp::http::mcp_http_client(self.cfg.mcp_allow_private)?;
                let auth = OAuthAuth::new(id, &url, s.clone(), http, extra, self.mcp.oauth_lock(id));
                // Renewing as the client will be saved when its secret is a new one, which the
                // authorization server may refuse; else as it is saved.
                let new_secret = saved_client.as_ref().is_none_or(|saved| saved.secret != c.secret);
                let auth = Arc::new(if new_secret { auth.as_client(c.clone()) } else { auth });
                signing_in = Some(auth.clone());
                Some(auth)
            }
            // Not signed in yet: it lists its tools once an admin has signed cedar in.
            (Some(_), _) => None,
        };
        let mut ended = false;
        let mut unchecked = None;
        let probed = match auth {
            Some(auth) if enabled => match self.probe(&url, auth).await? {
                Ok(found) => Some(found),
                // Without OAuth, or with a new client secret the authorization server refused (a
                // mistyped one, most likely), the save is refused.
                Err(e) if signing_in.as_ref().is_none_or(|a| a.refused_client()) => return Err(unprobed(e)),
                Err(e) => {
                    // Renewing found that the sign-in had ended, and forgot it: the server is saved
                    // as one cedar isn't signed in to any more, rather than not at all. Any other
                    // failure (a token the server refuses, an authorization server out of reach)
                    // is saved with the server, which lists its tools once it answers.
                    let gone = match secrets {
                        Some(s) if signed_in => !oauth::signed_in(s, id).await?,
                        _ => false,
                    };
                    ended = gone;
                    if !gone {
                        unchecked = Some(e);
                    }
                    None
                }
            },
            _ => None,
        };

        let _guard = self.changing.lock().await;
        if let Some(secrets) = secrets {
            for (name, value, new) in &headers {
                if *new {
                    secrets
                        .put(&secrets::mcp_header(id, name), value, &json!({ "last4": secrets::last4(value) }))
                        .await?;
                }
            }
            for name in saved.iter().filter(|n| !headers.iter().any(|(k, _, _)| k == *n)) {
                secrets.delete(&secrets::mcp_header(id, name)).await?;
            }
            // A renewal under way ends first, so the tokens it saves are kept or forgotten here.
            let _tokens = self.mcp.oauth_lock(id).lock_owned().await;
            // Another save may have changed the client since it was read, and a sign-in given that
            // one tokens: they are not this client's.
            keep_tokens = keep_tokens && oauth::saved_client(secrets, id).await? == saved_client;
            match &client {
                Some(c) => oauth::save_client(secrets, id, c).await?,
                None => {
                    secrets.delete(&secrets::mcp_oauth_client(id)).await?;
                }
            }
            if !keep_tokens {
                secrets.delete(&secrets::mcp_oauth_tokens(id)).await?;
            }
        }
        let names: Vec<String> = headers.iter().map(|(k, _, _)| k.clone()).collect();
        // Signing in is another identity at the server, as a header is: one no header name can
        // stand for, so trading a fixed Authorization header for it is a change too.
        let mut identity = names.clone();
        if client.is_some() {
            identity.push("(oauth)".into());
        }
        let fingerprint = review::fingerprint(&url, &identity, &tools);
        let mut row = server_row(old.as_ref(), id, &body.label, &url, names, tools.clone(), &approvals, enabled, "api", fingerprint.clone());
        if client.is_some() && !keep_tokens {
            // Signed in as another client, at another authorization server or for another scope, if
            // at all: what the server last answered is not what it will answer now, and Cedar waits
            // for a sign-in.
            row.last_checked_at = None;
            row.last_error = None;
            row.last_error_kind = None;
        }
        if ended {
            row.last_checked_at = Some(now_ms());
            row.last_error = Some("the OAuth sign-in has ended; sign in again".into());
            row.last_error_kind = Some("unauthorized".into());
        }
        if let Some(e) = unchecked {
            row.last_checked_at = Some(now_ms());
            row.last_error_kind = Some(if matches!(e, McpError::Unauthorized) { "unauthorized" } else { "unreachable" }.into());
            row.last_error = Some(crate::mcp::store::last_error_text(format_args!("{:#}", anyhow::Error::new(e))));
        }
        if let Some((info, _)) = &probed {
            row.era = Some(match info.era { crate::mcp::Era::Modern => "modern", crate::mcp::Era::Legacy => "legacy" }.into());
            row.protocol_version = Some(info.protocol_version.clone());
            row.server_name = info.name.clone();
            row.server_version = info.version.clone();
            row.last_checked_at = Some(now_ms());
            row.last_error = None;
            row.last_error_kind = None;
        }
        self.store.put_mcp_server(&row).await?;
        if old.as_ref().is_some_and(|o| o.fingerprint != fingerprint) {
            self.store.mcp_review_again(id).await?;
        }
        if let Some((_, listing)) = probed {
            let taken = self.taken_names(&self.tools.load());
            let (listed, note) = listed_tools(&fingerprint, &tools, listing.tools);
            self.store.mcp_sync_tools(id, listed, &taken).await?;
            if note.is_some() {
                let mut row = row;
                row.last_error = note;
                self.store.put_mcp_server(&row).await?;
            }
        }
        self.reload().await?;
        tracing::info!(server = %id, "MCP server saved");
        drop(_guard);
        self.server_json(&self.server_row(id).await?).await
    }

    /// `DELETE /v1/admin/mcp/{id}`.
    pub async fn remove_mcp_server(&self, id: &str) -> Result<(), AppError> {
        self.mcp_on()?;
        let row = self.server_row(id).await?;
        if row.source == "file" {
            return Err(AppError::Conflict(MSG_FILE_SERVER.into()));
        }
        let _guard = self.changing.lock().await;
        if let Some(secrets) = &self.secrets {
            // A renewal under way ends first: the tokens it saves go with the rest.
            let _tokens = self.mcp.oauth_lock(id).lock_owned().await;
            for name in secrets.names_with_prefix(&secrets::mcp_prefix(id)).await? {
                secrets.delete(&name).await?;
            }
        }
        self.store.delete_mcp_server(id).await?;
        self.reload().await?;
        tracing::info!(server = %id, "MCP server removed");
        Ok(())
    }

    /// `POST /v1/admin/mcp/{id}/authorize`: start signing cedar in to a server that asks for
    /// OAuth: the link to send the admin's browser to. The browser comes back to `redirect_uri`
    /// with a code and a state that works once (`callback`).
    pub async fn authorize_mcp_server(&self, id: &str, redirect_uri: &str) -> Result<Value, AppError> {
        self.mcp_on()?;
        let row = self.server_row(id).await?;
        let secrets = self.writable(false)?;
        let client = oauth::saved_client(secrets, id)
            .await?
            .ok_or_else(|| AppError::Conflict("this server does not sign in with OAuth: give it an OAuth client first".into()))?;
        // MCP authorization: the way back is an https URL, or one on this computer.
        let on_this_computer = |u: &reqwest::Url| {
            let host = u.host_str().unwrap_or_default();
            host.eq_ignore_ascii_case("localhost")
                || host.trim_start_matches('[').trim_end_matches(']').parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
        };
        let redirect = reqwest::Url::parse(redirect_uri)
            .ok()
            .filter(|u| (u.scheme() == "https" || (u.scheme() == "http" && on_this_computer(u))) && redirect_uri.len() <= 500)
            .ok_or_else(|| bad("redirect_uri must be an https URL, or an http one on this computer (localhost)"))?;
        let state = oauth::new_state(id);
        let http = crate::mcp::http::mcp_http_client(self.cfg.mcp_allow_private)?;
        let sign_in = oauth::begin(&http, &row.url, &client, redirect.as_str(), &state, self.cfg.mcp_allow_private)
            .await
            .map_err(bad)?;
        let mut pending = self.mcp_sign_ins.lock().unwrap();
        pending.retain(|_, (at, _)| at.elapsed() < OAUTH_STATE_TTL);
        if pending.len() >= MAX_PENDING_STATES {
            return Err(AppError::TooManyRequests("too many sign-ins to MCP servers in progress; try again in a few minutes".into()));
        }
        pending.insert(state, (Instant::now(), sign_in.pending));
        Ok(json!({ "url": sign_in.url }))
    }

    /// `POST /v1/admin/mcp/{id}/callback`: finish a sign-in with what the browser brought back:
    /// trade the code for tokens, keep them encrypted, and list the server's tools, which then
    /// wait for review. `iss` is the authorization server's name in its answer, when it gives it.
    pub async fn mcp_server_callback(&self, id: &str, state: &str, code: &str, iss: Option<&str>) -> Result<Value, AppError> {
        self.mcp_on()?;
        let pending = match self.mcp_sign_ins.lock().unwrap().remove(state) {
            Some((at, pending)) if at.elapsed() < OAUTH_STATE_TTL && oauth::state_server(state) == Some(id) => pending,
            _ => return Err(bad("this sign-in link is unknown, used, or expired; start again")),
        };
        if code.is_empty() || code.len() > 2000 {
            return Err(bad("code is missing or malformed"));
        }
        let secrets = self.writable(false)?;
        // The tokens are for the server and the client the sign-in started with: an admin may
        // have changed either since, before the code is traded or while it is.
        let unchanged = || async {
            let row = self.server_row(id).await?;
            let client = oauth::saved_client(secrets, id).await?.filter(|c| c.id == pending.client_id);
            // The client moved to another authorization server: its secret is not for this one. Or it
            // asks for another scope now: the tokens would be for the one before.
            match client {
                Some(client) if row.url == pending.server_url && client.issuer == pending.issuer && client.scope == pending.scope => {
                    Ok(client)
                }
                _ => Err(AppError::Conflict("the server changed since this sign-in started; start again".into())),
            }
        };
        let client = unchanged().await?;
        let http = crate::mcp::http::mcp_http_client(self.cfg.mcp_allow_private)?;
        let (tokens, _) = oauth::finish(&http, &pending, code, iss, &client).await.map_err(bad)?;
        {
            let _guard = self.changing.lock().await;
            // After a renewal under way, which would otherwise save over the new tokens.
            let _tokens = self.mcp.oauth_lock(id).lock_owned().await;
            unchanged().await?;
            oauth::save_tokens(secrets, id, &tokens).await?;
        }
        tracing::info!(server = %id, "signed in to an MCP server with OAuth");
        // Its tools, now that it answers.
        if let Some(rt) = self.mcp.get(id) {
            rt.invalidate();
            let taken = self.taken_names(&self.tools.load());
            if let Err(e) = rt.refresh(&self.store, true, &taken).await {
                tracing::warn!(server = %id, error = %e, "listing an MCP server's tools once signed in");
            }
        }
        self.server_json(&self.server_row(id).await?).await
    }

    /// `POST /v1/admin/mcp/{id}/refresh`: list the server's tools now.
    pub async fn refresh_mcp_server(&self, id: &str) -> Result<Value, AppError> {
        self.mcp_on()?;
        let row = self.server_row(id).await?;
        let rt = self.mcp.get(id).ok_or_else(|| AppError::Conflict("this server is turned off".into()))?;
        rt.invalidate();
        let taken = self.taken_names(&self.tools.load());
        let report = rt.refresh(&self.store, true, &taken).await.map_err(|e| bad(format!("{:#}", anyhow::Error::new(e))))?;
        let row = self.store.mcp_server(id).await?.unwrap_or(row);
        let mut out = json!({ "added": report.added, "changed": report.changed, "gone": report.gone, "unchanged": report.unchanged });
        out["server"] = self.server_json(&row).await?;
        Ok(out)
    }

    /// `GET /v1/admin/mcp/{id}/tools`.
    pub async fn mcp_tools_status(&self, id: &str) -> Result<Value, AppError> {
        self.mcp_on()?;
        let row = self.server_row(id).await?;
        let tools = self.store.mcp_tools(id).await?;
        let set = self.tools.load_full();
        let mut others: Vec<String> = set.base_names().into_iter().collect();
        others.extend(self.store.mcp_tool_names().await?);
        let tools: Vec<Value> = tools
            .iter()
            .map(|t| {
                let others: Vec<&str> = others.iter().map(String::as_str).filter(|n| *n != t.name).collect();
                tool_review(&row, t, &others)
            })
            .collect();
        Ok(json!({ "tools": tools }))
    }

    /// `PATCH /v1/admin/mcp/{id}/tools/{remote}`.
    pub async fn review_mcp_tool(&self, id: &str, remote: &str, body: ReviewTool, by: &str) -> Result<Value, AppError> {
        self.mcp_on()?;
        let row = self.server_row(id).await?;
        let mut changes = Vec::new();
        if let Some(status) = &body.status {
            changes.push(match status.as_str() {
                "approved" => ReviewChange::Approve {
                    sha: body.sha.clone().ok_or_else(|| bad("give the sha of the definition you reviewed"))?,
                },
                "blocked" => ReviewChange::Block,
                "pending" => ReviewChange::Unblock,
                _ => return Err(bad("status must be approved, blocked or pending")),
            });
        }
        if let Some(w) = body.writes {
            changes.push(ReviewChange::Writes(w));
        }
        if let Some(d) = &body.description {
            if d.as_ref().is_some_and(|d| d.trim().is_empty() || d.len() > 2000) {
                return Err(bad("description must be 1 to 2000 bytes"));
            }
            changes.push(ReviewChange::Description(d.clone()));
        }
        if changes.is_empty() {
            return Err(bad("give status, writes or description"));
        }
        if row.source == "file" && changes.iter().any(|c| matches!(c, ReviewChange::Writes(_) | ReviewChange::Description(_))) {
            return Err(AppError::Conflict(MSG_FILE_SERVER.into()));
        }
        let mut last = None;
        for change in changes {
            last = Some(self.apply_review(id, remote, change, by).await?);
        }
        self.rebuild(id).await?;
        let others: Vec<String> = self.tools.load().base_names().into_iter().collect();
        let others: Vec<&str> = others.iter().map(String::as_str).collect();
        Ok(tool_review(&row, &last.expect("at least one change"), &others))
    }

    async fn apply_review(&self, id: &str, remote: &str, change: ReviewChange, by: &str) -> Result<McpToolRow, AppError> {
        self.store.mcp_review(id, remote, change, by).await.map_err(|e| match e.downcast_ref::<ReviewRefused>() {
            Some(ReviewRefused::NotFound) => AppError::NotFound("no such tool on this server"),
            Some(why) => AppError::Conflict(format!("{remote} can't be approved: {why}")),
            None => e.into(),
        })
    }

    async fn rebuild(&self, id: &str) -> Result<(), AppError> {
        if let Some(rt) = self.mcp.get(id) {
            rt.rebuild_offered(&self.store).await?;
        }
        Ok(())
    }

    /// `POST /v1/admin/mcp/{id}/tools/approve`: approve several tools, each with the sha of the
    /// definition the admin was shown. One whose definition changed since is skipped.
    pub async fn approve_mcp_tools(&self, id: &str, wanted: &[ApproveTool], by: &str) -> Result<Value, AppError> {
        self.mcp_on()?;
        self.server_row(id).await?;
        if wanted.is_empty() || wanted.len() > MAX_TOOLS_PER_SERVER {
            return Err(bad(format!("tools must have 1 to {MAX_TOOLS_PER_SERVER} entries")));
        }
        let tools = self.store.mcp_tools(id).await?;
        let mut approved = Vec::new();
        let mut skipped = Vec::new();
        for t in wanted {
            if !tools.iter().any(|r| r.remote_name == t.name) {
                skipped.push(json!({ "name": t.name, "reason": "no such tool on this server" }));
                continue;
            }
            match self.apply_review(id, &t.name, ReviewChange::Approve { sha: t.sha.clone() }, by).await {
                Ok(_) => approved.push(t.name.clone()),
                Err(AppError::Conflict(why)) => skipped.push(json!({ "name": t.name, "reason": why })),
                Err(e) => return Err(e),
            }
        }
        self.rebuild(id).await?;
        Ok(json!({ "approved": approved, "skipped": skipped }))
    }

    /// `GET /v1/admin/mcp/{id}/reviews`.
    pub async fn mcp_reviews_status(&self, id: &str) -> Result<Value, AppError> {
        self.mcp_on()?;
        self.server_row(id).await?;
        Ok(json!({ "reviews": self.store.mcp_reviews(id, 200).await? }))
    }
}

/// Whether two URLs have the same scheme, host and port.
fn same_origin(a: &str, b: &str) -> bool {
    match (reqwest::Url::parse(a), reqwest::Url::parse(b)) {
        (Ok(a), Ok(b)) => a.origin() == b.origin(),
        _ => false,
    }
}

/// A server's row as it is saved, keeping what its last check found unless it is another server
/// now (another fingerprint).
#[allow(clippy::too_many_arguments)]
fn server_row(
    old: Option<&McpServerRow>,
    id: &str,
    label: &str,
    url: &str,
    header_names: Vec<String>,
    tool_filter: Vec<String>,
    approvals: &str,
    enabled: bool,
    source: &str,
    fingerprint: String,
) -> McpServerRow {
    let now = now_ms();
    let same = old.filter(|o| o.fingerprint == fingerprint);
    McpServerRow {
        id: id.into(),
        label: label.into(),
        url: url.into(),
        header_names,
        tool_filter,
        approvals: approvals.into(),
        enabled,
        source: source.into(),
        fingerprint,
        era: same.and_then(|o| o.era.clone()),
        protocol_version: same.and_then(|o| o.protocol_version.clone()),
        server_name: same.and_then(|o| o.server_name.clone()),
        server_version: same.and_then(|o| o.server_version.clone()),
        last_checked_at: same.and_then(|o| o.last_checked_at),
        last_error: same.and_then(|o| o.last_error.clone()),
        last_error_kind: same.and_then(|o| o.last_error_kind.clone()),
        created_at: old.map_or(now, |o| o.created_at),
        updated_at: now,
    }
}

/// A tool as an admin reviews it.
fn tool_review(server: &McpServerRow, t: &McpToolRow, others: &[&str]) -> Value {
    let d = &t.definition;
    let annotations: Option<Annotations> = serde_json::from_value(d["annotations"].clone()).ok().flatten();
    let effects = acl::effects(t.writes_override, annotations.as_ref());
    json!({
        "remote_name": t.remote_name, "name": t.name, "title": title_of(d, &t.remote_name),
        // What an approval names, so it approves this definition and no later one.
        "sha": t.definition_sha,
        "status": t.status.as_str(), "changed": t.status == review::Review::Pending && t.approved_sha.is_some(),
        "problem": t.problem, "effects": if effects.is_write() { "write" } else { "read" },
        "writes_override": t.writes_override, "description_override": t.description_override,
        "definition": d, "approved_definition": t.approved_definition,
        "as_model_sees": {
            "name": t.name,
            "description": acl::server_description(&server.label, d["description"].as_str().unwrap_or_default(), t.description_override.as_deref()),
            "input_schema": acl::input_schema(&d["inputSchema"]).ok(),
        },
        "lint": review::lint(d, others),
        "first_seen_at": crate::store::to_dt(t.first_seen_at),
        "reviewed_at": ms_to_json(t.reviewed_at), "reviewed_by": t.reviewed_by,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_secret_given_stays_out_of_debug_output() {
        let given = json!({ "client_id": "cedar", "client_secret": "the-client-secret", "issuer": "https://sso.example.com" });
        let setting: OAuthSetting = serde_json::from_value(given).unwrap();
        let shown = format!("{setting:?}");
        assert!(!shown.contains("the-client-secret"), "{shown}");
        assert!(shown.contains("https://sso.example.com"), "the rest is shown: {shown}");
    }
}
