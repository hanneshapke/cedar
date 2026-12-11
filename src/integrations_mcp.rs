//! What admins do with MCP servers (`/v1/admin/mcp*`), and the tools of a run with them. A child
//! module of `integrations`, for its private fields.

use super::Integrations;
use crate::error::AppError;
use crate::mcp::registry::{listed_tools, title_of};
use crate::mcp::{
    acl, review, validate, Annotations, McpError, McpServerRow, McpToolRow, McpTransport, ReviewChange,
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
use std::time::Duration;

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

fn bad(e: impl std::fmt::Display) -> AppError {
    AppError::BadRequest(e.to_string())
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

    /// Connect to a server and list its tools, with the headers given.
    async fn probe(&self, url: &str, headers: &[(String, String)]) -> Result<(ServerInfo, crate::mcp::Listing), AppError> {
        let pairs = validate::headers(headers).map_err(bad)?;
        let transport = RmcpTransport::new(
            url,
            crate::mcp::http::mcp_http_client(self.cfg.mcp_allow_private)?,
            Arc::new(StaticHeaders::new(pairs)),
        );
        let found = async {
            let info = transport.discover(PROBE_TIMEOUT).await?;
            let listing = transport.list_tools(PROBE_TIMEOUT).await?;
            Ok::<_, McpError>((info, listing))
        }
        .await;
        found.map_err(|e| bad(format!("{:#}", anyhow::Error::new(e))))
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
        let (info, listing) = self.probe(url.as_str(), &headers).await?;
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
        let secrets = if headers.is_empty() && saved.is_empty() { self.secrets.as_ref() } else { Some(self.writable(false)?) };
        let enabled = body.enabled.or(old.as_ref().map(|r| r.enabled)).unwrap_or(true);
        let pairs: Vec<(String, String)> = headers.iter().map(|(k, v, _)| (k.clone(), v.clone())).collect();
        let probed = if enabled { Some(self.probe(&url, &pairs).await?) } else { None };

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
        }
        let names: Vec<String> = headers.iter().map(|(k, _, _)| k.clone()).collect();
        let fingerprint = review::fingerprint(&url, &names, &tools);
        let mut row = server_row(old.as_ref(), id, &body.label, &url, names, tools.clone(), &approvals, enabled, "api", fingerprint.clone());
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
            for name in secrets.names_with_prefix(&secrets::mcp_prefix(id)).await? {
                secrets.delete(&name).await?;
            }
        }
        self.store.delete_mcp_server(id).await?;
        self.reload().await?;
        tracing::info!(server = %id, "MCP server removed");
        Ok(())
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
