//! The store's MCP section: servers an admin added, their tools and every review of them
//! (migration 0027). Kept apart from `store.rs` for size; it is the same `Store`.

use super::acl;
use super::review::{self, Review};
use super::transport::{McpError, ServerInfo};
use crate::store::{now_ms, Store};
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use sqlx::sqlite::SqliteRow;
use sqlx::Row;
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq)]
pub struct McpServerRow {
    pub id: String,
    pub label: String,
    pub url: String,
    pub header_names: Vec<String>,
    pub tool_filter: Vec<String>,
    pub approvals: String,
    pub enabled: bool,
    pub source: String,
    pub fingerprint: String,
    pub era: Option<String>,
    pub protocol_version: Option<String>,
    pub server_name: Option<String>,
    pub server_version: Option<String>,
    pub last_checked_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_kind: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct McpToolRow {
    pub server_id: String,
    pub remote_name: String,
    pub name: String,
    pub definition: Value,
    pub definition_sha: String,
    pub approved_sha: Option<String>,
    pub approved_definition: Option<Value>,
    pub status: Review,
    pub problem: Option<String>,
    pub writes_override: Option<bool>,
    pub description_override: Option<String>,
    pub first_seen_at: i64,
    pub updated_at: i64,
    pub reviewed_at: Option<i64>,
    pub reviewed_by: Option<String>,
}

impl McpToolRow {
    pub fn offered(&self) -> bool {
        review::offered(self.status, self.approved_sha.as_deref(), &self.definition_sha, self.problem.as_deref())
    }
}

pub struct ListedTool {
    pub remote_name: String,
    pub definition: Value,
    pub sha: String,
    pub problem: Option<&'static str>,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct SyncReport {
    pub added: Vec<String>,
    pub changed: Vec<String>,
    pub gone: Vec<String>,
    pub unchanged: usize,
}

impl SyncReport {
    pub fn unchanged() -> Self {
        Self::default()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ReviewChange {
    /// With the sha of the definition the admin was shown: another one is not approved.
    Approve { sha: String },
    Block,
    Unblock,
    Writes(Option<bool>),
    Description(Option<String>),
}

/// Why a review can't be made, said to the admin as a 409.
#[derive(Debug, thiserror::Error)]
pub enum ReviewRefused {
    #[error("the server doesn't list it any more")]
    Gone,
    #[error("{}", problem_text(.0))]
    Problem(String),
    #[error("no such tool")]
    NotFound,
    #[error("its definition changed since it was shown to you; look at it again")]
    Changed,
}

fn problem_text(p: &str) -> &'static str {
    match p {
        "schema_too_large" => "its input schema is larger than 32 KiB",
        _ => "its input schema is not a JSON object",
    }
}

/// What a failed check keeps as a server's `last_error`: the first 500 characters of `error`, the
/// server's own message being as long as it likes.
pub fn last_error_text(error: impl std::fmt::Display) -> String {
    error.to_string().chars().take(500).collect()
}

const SERVER_COLS: &str = "id, label, url, header_names, tool_filter, approvals, enabled, source, fingerprint, era, \
    protocol_version, server_name, server_version, last_checked_at, last_error, last_error_kind, created_at, updated_at";
const TOOL_COLS: &str = "server_id, remote_name, name, definition, definition_sha, approved_sha, approved_definition, \
    status, problem, writes_override, description_override, first_seen_at, updated_at, reviewed_at, reviewed_by";

fn server_from_row(r: &SqliteRow) -> Result<McpServerRow> {
    Ok(McpServerRow {
        id: r.try_get("id")?,
        label: r.try_get("label")?,
        url: r.try_get("url")?,
        header_names: serde_json::from_str(r.try_get::<&str, _>("header_names")?)?,
        tool_filter: serde_json::from_str(r.try_get::<&str, _>("tool_filter")?)?,
        approvals: r.try_get("approvals")?,
        enabled: r.try_get::<i64, _>("enabled")? != 0,
        source: r.try_get("source")?,
        fingerprint: r.try_get("fingerprint")?,
        era: r.try_get("era")?,
        protocol_version: r.try_get("protocol_version")?,
        server_name: r.try_get("server_name")?,
        server_version: r.try_get("server_version")?,
        last_checked_at: r.try_get("last_checked_at")?,
        last_error: r.try_get("last_error")?,
        last_error_kind: r.try_get("last_error_kind")?,
        created_at: r.try_get("created_at")?,
        updated_at: r.try_get("updated_at")?,
    })
}

fn tool_from_row(r: &SqliteRow) -> Result<McpToolRow> {
    let status: String = r.try_get("status")?;
    Ok(McpToolRow {
        server_id: r.try_get("server_id")?,
        remote_name: r.try_get("remote_name")?,
        name: r.try_get("name")?,
        definition: serde_json::from_str(r.try_get::<&str, _>("definition")?)?,
        definition_sha: r.try_get("definition_sha")?,
        approved_sha: r.try_get("approved_sha")?,
        approved_definition: r
            .try_get::<Option<String>, _>("approved_definition")?
            .map(|s| serde_json::from_str(&s))
            .transpose()?,
        status: Review::parse(&status).ok_or_else(|| anyhow!("unknown review status {status:?}"))?,
        problem: r.try_get("problem")?,
        writes_override: r.try_get::<Option<i64>, _>("writes_override")?.map(|v| v != 0),
        description_override: r.try_get("description_override")?,
        first_seen_at: r.try_get("first_seen_at")?,
        updated_at: r.try_get("updated_at")?,
        reviewed_at: r.try_get("reviewed_at")?,
        reviewed_by: r.try_get("reviewed_by")?,
    })
}

async fn log_review(
    tx: &mut sqlx::SqliteConnection,
    server_id: &str,
    remote: &str,
    from: Option<Review>,
    to: Review,
    sha: &str,
    by: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO mcp_reviews (server_id, remote_name, from_status, to_status, sha, by, at) VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(server_id)
    .bind(remote)
    .bind(from.map(Review::as_str))
    .bind(to.as_str())
    .bind(sha)
    .bind(by)
    .bind(now_ms())
    .execute(&mut *tx)
    .await?;
    tracing::info!(server = %server_id, tool = %remote, from = from.map(Review::as_str).unwrap_or("new"), to = to.as_str(), by, "MCP tool reviewed");
    Ok(())
}

impl Store {
    pub async fn mcp_servers(&self) -> Result<Vec<McpServerRow>> {
        let rows = sqlx::query(&format!("SELECT {SERVER_COLS} FROM mcp_servers ORDER BY id"))
            .fetch_all(self.pool())
            .await?;
        rows.iter().map(server_from_row).collect()
    }

    pub async fn mcp_server(&self, id: &str) -> Result<Option<McpServerRow>> {
        let row = sqlx::query(&format!("SELECT {SERVER_COLS} FROM mcp_servers WHERE id = ?"))
            .bind(id)
            .fetch_optional(self.pool())
            .await?;
        row.as_ref().map(server_from_row).transpose()
    }

    /// Save a server's configuration. What its last check found is kept, unless the fingerprint
    /// changed, which makes it another server: then it is forgotten.
    pub async fn put_mcp_server(&self, row: &McpServerRow) -> Result<()> {
        sqlx::query(
            "INSERT INTO mcp_servers (id, label, url, header_names, tool_filter, approvals, enabled, source, fingerprint, \
             era, protocol_version, server_name, server_version, last_checked_at, last_error, last_error_kind, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT (id) DO UPDATE SET label = excluded.label, url = excluded.url, header_names = excluded.header_names, \
             tool_filter = excluded.tool_filter, approvals = excluded.approvals, enabled = excluded.enabled, \
             source = excluded.source, fingerprint = excluded.fingerprint, era = excluded.era, \
             protocol_version = excluded.protocol_version, server_name = excluded.server_name, \
             server_version = excluded.server_version, last_checked_at = excluded.last_checked_at, \
             last_error = excluded.last_error, last_error_kind = excluded.last_error_kind, updated_at = excluded.updated_at",
        )
        .bind(&row.id)
        .bind(&row.label)
        .bind(&row.url)
        .bind(serde_json::to_string(&row.header_names)?)
        .bind(serde_json::to_string(&row.tool_filter)?)
        .bind(&row.approvals)
        .bind(row.enabled as i64)
        .bind(&row.source)
        .bind(&row.fingerprint)
        .bind(&row.era)
        .bind(&row.protocol_version)
        .bind(&row.server_name)
        .bind(&row.server_version)
        .bind(row.last_checked_at)
        .bind(&row.last_error)
        .bind(&row.last_error_kind)
        .bind(row.created_at)
        .bind(row.updated_at)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Remove a server and its tools (the reviews stay), and fail the calls of its tools still
    /// waiting for their owner. False if there was no such server.
    pub async fn delete_mcp_server(&self, id: &str) -> Result<bool> {
        let mut tx = self.pool().begin().await?;
        sqlx::query("DELETE FROM mcp_tools WHERE server_id = ?").bind(id).execute(&mut *tx).await?;
        let gone = sqlx::query("DELETE FROM mcp_servers WHERE id = ?").bind(id).execute(&mut *tx).await?;
        sqlx::query(
            "UPDATE held_calls SET status = 'failed', output = 'the MCP server was removed', decided_at = ? \
             WHERE server_id = ? AND status = 'pending'",
        )
        .bind(now_ms())
        .bind(id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(gone.rows_affected() > 0)
    }

    /// What the last check of a server found; `note`, what a listing that worked left out.
    pub async fn mcp_server_checked(&self, id: &str, outcome: Result<&ServerInfo, &McpError>, note: Option<&str>) -> Result<()> {
        match outcome {
            Ok(info) => {
                sqlx::query(
                    "UPDATE mcp_servers SET era = ?, protocol_version = ?, server_name = ?, server_version = ?, \
                     last_checked_at = ?, last_error = ?, last_error_kind = NULL WHERE id = ?",
                )
                .bind(serde_json::to_value(info.era)?.as_str().map(str::to_string))
                .bind(&info.protocol_version)
                .bind(&info.name)
                .bind(&info.version)
                .bind(now_ms())
                .bind(note)
                .bind(id)
                .execute(self.pool())
                .await?;
            }
            Err(e) => {
                let kind = if matches!(e, McpError::Unauthorized) { "unauthorized" } else { "unreachable" };
                let text = last_error_text(e);
                sqlx::query("UPDATE mcp_servers SET last_checked_at = ?, last_error = ?, last_error_kind = ? WHERE id = ?")
                    .bind(now_ms())
                    .bind(text)
                    .bind(kind)
                    .bind(id)
                    .execute(self.pool())
                    .await?;
            }
        }
        Ok(())
    }

    /// A server's tools, in the order they were first seen.
    pub async fn mcp_tools(&self, server_id: &str) -> Result<Vec<McpToolRow>> {
        let rows = sqlx::query(&format!(
            "SELECT {TOOL_COLS} FROM mcp_tools WHERE server_id = ? ORDER BY first_seen_at, remote_name"
        ))
        .bind(server_id)
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(tool_from_row).collect()
    }

    pub async fn mcp_tool(&self, server_id: &str, remote: &str) -> Result<Option<McpToolRow>> {
        let row = sqlx::query(&format!("SELECT {TOOL_COLS} FROM mcp_tools WHERE server_id = ? AND remote_name = ?"))
            .bind(server_id)
            .bind(remote)
            .fetch_optional(self.pool())
            .await?;
        row.as_ref().map(tool_from_row).transpose()
    }

    /// The names given to every server's tools.
    pub async fn mcp_tool_names(&self) -> Result<HashSet<String>> {
        let names: Vec<String> = sqlx::query_scalar("SELECT name FROM mcp_tools").fetch_all(self.pool()).await?;
        Ok(names.into_iter().collect())
    }

    /// Apply a listing: new tools wait for review, changed ones go back to it, missing ones are
    /// gone. [`review::next`] decides every status.
    /// A server's URL, header names or tool filter changed: what was approved was approved for
    /// another server, so its approved tools wait for review again (the approved definition is
    /// kept, so the review shows what changed).
    pub async fn mcp_review_again(&self, server_id: &str) -> Result<()> {
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        let rows = sqlx::query(&format!("SELECT {TOOL_COLS} FROM mcp_tools WHERE server_id = ? AND status = 'approved'"))
            .bind(server_id)
            .fetch_all(&mut *tx)
            .await?;
        let now = now_ms();
        for row in rows.iter().map(tool_from_row) {
            let row = row?;
            sqlx::query("UPDATE mcp_tools SET status = 'pending', updated_at = ? WHERE server_id = ? AND remote_name = ?")
                .bind(now)
                .bind(server_id)
                .bind(&row.remote_name)
                .execute(&mut *tx)
                .await?;
            log_review(&mut tx, server_id, &row.remote_name, Some(row.status), Review::Pending, &row.definition_sha, "cedar").await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn mcp_sync_tools(
        &self,
        server_id: &str,
        listed: Vec<ListedTool>,
        taken_elsewhere: &HashSet<String>,
    ) -> Result<SyncReport> {
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        let rows = sqlx::query(&format!("SELECT {TOOL_COLS} FROM mcp_tools WHERE server_id = ?"))
            .bind(server_id)
            .fetch_all(&mut *tx)
            .await?;
        let existing: Vec<McpToolRow> = rows.iter().map(tool_from_row).collect::<Result<_>>()?;
        let mut stored_names: HashSet<String> =
            sqlx::query_scalar::<_, String>("SELECT name FROM mcp_tools").fetch_all(&mut *tx).await?.into_iter().collect();
        let mut report = SyncReport::default();
        let now = now_ms();
        let listed_names: HashSet<&str> = listed.iter().map(|t| t.remote_name.as_str()).collect();
        // Keep the server's order in `first_seen_at` for new tools.
        for (i, t) in listed.iter().enumerate() {
            let definition = review::canonical(&t.definition);
            match existing.iter().find(|r| r.remote_name == t.remote_name) {
                Some(row) => {
                    let to = review::next(Some((row.status, row.approved_sha.as_deref())), Some(&t.sha));
                    // An admin's override was about the definition they read: a new one drops it.
                    let rewritten = review::canonical(&row.definition) != definition;
                    sqlx::query(
                        "UPDATE mcp_tools SET definition = ?, definition_sha = ?, problem = ?, status = ?, updated_at = ?, \
                         writes_override = CASE WHEN ? THEN NULL ELSE writes_override END, \
                         description_override = CASE WHEN ? THEN NULL ELSE description_override END \
                         WHERE server_id = ? AND remote_name = ?",
                    )
                    .bind(&definition)
                    .bind(&t.sha)
                    .bind(t.problem)
                    .bind(to.as_str())
                    .bind(now)
                    .bind(rewritten)
                    .bind(rewritten)
                    .bind(server_id)
                    .bind(&t.remote_name)
                    .execute(&mut *tx)
                    .await?;
                    if row.definition_sha != t.sha {
                        report.changed.push(row.name.clone());
                    } else {
                        report.unchanged += 1;
                    }
                    if to != row.status {
                        log_review(&mut tx, server_id, &t.remote_name, Some(row.status), to, &t.sha, "cedar").await?;
                    }
                }
                None => {
                    let name = acl::server_tool_name(server_id, &t.remote_name, |n| {
                        stored_names.contains(n) || taken_elsewhere.contains(n)
                    });
                    sqlx::query(&format!(
                        "INSERT INTO mcp_tools ({TOOL_COLS}) VALUES (?, ?, ?, ?, ?, NULL, NULL, 'pending', ?, NULL, NULL, ?, ?, NULL, NULL)"
                    ))
                    .bind(server_id)
                    .bind(&t.remote_name)
                    .bind(&name)
                    .bind(&definition)
                    .bind(&t.sha)
                    .bind(t.problem)
                    .bind(now + i as i64)
                    .bind(now)
                    .execute(&mut *tx)
                    .await?;
                    log_review(&mut tx, server_id, &t.remote_name, None, Review::Pending, &t.sha, "cedar").await?;
                    stored_names.insert(name.clone());
                    report.added.push(name);
                }
            }
        }
        for row in existing.iter().filter(|r| !listed_names.contains(r.remote_name.as_str())) {
            let to = review::next(Some((row.status, row.approved_sha.as_deref())), None);
            if to != row.status {
                sqlx::query("UPDATE mcp_tools SET status = ?, updated_at = ? WHERE server_id = ? AND remote_name = ?")
                    .bind(to.as_str())
                    .bind(now)
                    .bind(server_id)
                    .bind(&row.remote_name)
                    .execute(&mut *tx)
                    .await?;
                log_review(&mut tx, server_id, &row.remote_name, Some(row.status), to, &row.definition_sha, "cedar").await?;
                report.gone.push(row.name.clone());
            }
        }
        tx.commit().await?;
        Ok(report)
    }

    /// An admin's decision about one tool. A refusal is a [`ReviewRefused`] in the error.
    pub async fn mcp_review(&self, server_id: &str, remote: &str, change: ReviewChange, by: &str) -> Result<McpToolRow> {
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        let Some(row) = sqlx::query(&format!("SELECT {TOOL_COLS} FROM mcp_tools WHERE server_id = ? AND remote_name = ?"))
            .bind(server_id)
            .bind(remote)
            .fetch_optional(&mut *tx)
            .await?
            .as_ref()
            .map(tool_from_row)
            .transpose()?
        else {
            bail!(ReviewRefused::NotFound);
        };
        let now = now_ms();
        let to = match &change {
            ReviewChange::Approve { sha } => {
                if row.status == Review::Gone {
                    bail!(ReviewRefused::Gone);
                }
                if row.definition_sha != *sha {
                    bail!(ReviewRefused::Changed);
                }
                if let Some(p) = &row.problem {
                    bail!(ReviewRefused::Problem(p.clone()));
                }
                sqlx::query("UPDATE mcp_tools SET status = 'approved', approved_sha = definition_sha, approved_definition = definition WHERE server_id = ? AND remote_name = ?")
                    .bind(server_id).bind(remote).execute(&mut *tx).await?;
                Review::Approved
            }
            ReviewChange::Block => {
                sqlx::query("UPDATE mcp_tools SET status = 'blocked' WHERE server_id = ? AND remote_name = ?")
                    .bind(server_id).bind(remote).execute(&mut *tx).await?;
                Review::Blocked
            }
            ReviewChange::Unblock => {
                sqlx::query("UPDATE mcp_tools SET status = 'pending', approved_sha = NULL, approved_definition = NULL WHERE server_id = ? AND remote_name = ?")
                    .bind(server_id).bind(remote).execute(&mut *tx).await?;
                Review::Pending
            }
            ReviewChange::Writes(w) => {
                sqlx::query("UPDATE mcp_tools SET writes_override = ? WHERE server_id = ? AND remote_name = ?")
                    .bind(w.map(|w| w as i64)).bind(server_id).bind(remote).execute(&mut *tx).await?;
                row.status
            }
            ReviewChange::Description(d) => {
                sqlx::query("UPDATE mcp_tools SET description_override = ? WHERE server_id = ? AND remote_name = ?")
                    .bind(d).bind(server_id).bind(remote).execute(&mut *tx).await?;
                row.status
            }
        };
        sqlx::query("UPDATE mcp_tools SET reviewed_at = ?, reviewed_by = ?, updated_at = ? WHERE server_id = ? AND remote_name = ?")
            .bind(now).bind(by).bind(now).bind(server_id).bind(remote).execute(&mut *tx).await?;
        if to != row.status {
            log_review(&mut tx, server_id, remote, Some(row.status), to, &row.definition_sha, by).await?;
        }
        let updated = sqlx::query(&format!("SELECT {TOOL_COLS} FROM mcp_tools WHERE server_id = ? AND remote_name = ?"))
            .bind(server_id)
            .bind(remote)
            .fetch_one(&mut *tx)
            .await?;
        let updated = tool_from_row(&updated)?;
        tx.commit().await?;
        Ok(updated)
    }

    /// A server's latest review changes, newest first.
    pub async fn mcp_reviews(&self, server_id: &str, limit: i64) -> Result<Vec<Value>> {
        let rows = sqlx::query(
            "SELECT remote_name, from_status, to_status, sha, by, at FROM mcp_reviews WHERE server_id = ? ORDER BY at DESC, id DESC LIMIT ?",
        )
        .bind(server_id)
        .bind(limit)
        .fetch_all(self.pool())
        .await?;
        rows.iter()
            .map(|r| {
                Ok(json!({
                    "tool": r.try_get::<String, _>("remote_name")?,
                    "from": r.try_get::<Option<String>, _>("from_status")?,
                    "to": r.try_get::<String, _>("to_status")?,
                    "sha": r.try_get::<String, _>("sha")?,
                    "by": r.try_get::<String, _>("by")?,
                    "at": crate::store::to_dt(r.try_get::<i64, _>("at")?),
                }))
            })
            .collect()
    }
}
