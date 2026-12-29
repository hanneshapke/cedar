//! SQLite persistence for runs, conversation messages and events.
//!
//! Uses runtime-checked queries (not the `query!` macros) so building doesn't need a database.

use crate::models::{
    event, Attachment, Event, HeldCall, ModelEntry, NewRun, Notification, PlanConfirm, PlanMode, Rating, Run,
    RunStatus, StoredMessage, Usage,
};
use crate::trace::{LlmCall, NewCall};
use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteRow, SqliteSynchronous,
};
use sqlx::{Row, SqlitePool};
use std::str::FromStr;
use std::time::Duration;
use uuid::Uuid;

const RUN_COLS: &str = "id, owner, status, prompt, system, model_id, model, reasoning, max_turns, \
    turns, final_text, stop_reason, error, input_tokens, output_tokens, parent_id, workspace_id, \
    workspace_reused, tools, skills, plan, plan_confirm, interactive, hold_writes, guide, guide_display, operate, locale, timezone, callback_url, rating, import_attachments, model_auto, private, created_at, started_at, finished_at";

/// What `GET /v1/events` and the webhook worker read for a notification: the row joined with
/// its run's final state.
const NOTIFICATION_COLS: &str = "n.id, n.run_id, n.seq, r.status, r.stop_reason, r.error, \
    r.parent_id, r.finished_at";

const MODEL_COLS: &str =
    "id, label, model, base_url, reasoning_levels, default_reasoning, multimodal, video, max_tokens, \
    context_window, is_default, price_input_usd_per_m, price_output_usd_per_m, position, listed_models, created_at, \
    updated_at";

pub(crate) fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

pub(crate) fn to_dt(ms: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(ms).unwrap_or_default()
}

fn run_from_row(r: &SqliteRow) -> Result<Run> {
    let status: &str = r.try_get("status")?;
    let id = Uuid::parse_str(r.try_get::<&str, _>("id")?)?;
    Ok(Run {
        id,
        owner: r.try_get("owner")?,
        status: RunStatus::parse(status).ok_or_else(|| anyhow!("unknown run status {status:?}"))?,
        prompt: r.try_get("prompt")?,
        system: r.try_get("system")?,
        model_id: r.try_get("model_id")?,
        model: r.try_get("model")?,
        reasoning: r.try_get("reasoning")?,
        model_auto: r.try_get::<i64, _>("model_auto")? != 0,
        max_turns: r.try_get::<i64, _>("max_turns")? as u32,
        turns: r.try_get::<i64, _>("turns")? as u32,
        final_text: r.try_get("final_text")?,
        stop_reason: r.try_get("stop_reason")?,
        error: r.try_get("error")?,
        usage: Usage {
            input_tokens: r.try_get::<i64, _>("input_tokens")? as u64,
            output_tokens: r.try_get::<i64, _>("output_tokens")? as u64,
        },
        parent_id: r
            .try_get::<Option<&str>, _>("parent_id")?
            .map(Uuid::parse_str)
            .transpose()?,
        workspace_id: r
            .try_get::<Option<&str>, _>("workspace_id")?
            .map(Uuid::parse_str)
            .transpose()?
            .unwrap_or(id),
        workspace_reused: r.try_get("workspace_reused")?,
        tools: r
            .try_get::<Option<&str>, _>("tools")?
            .map(serde_json::from_str)
            .transpose()?,
        skills: r
            .try_get::<Option<&str>, _>("skills")?
            .map(serde_json::from_str)
            .transpose()?
            .unwrap_or_default(),
        callback_url: r.try_get("callback_url")?,
        plan: PlanMode::parse(r.try_get("plan")?).unwrap_or_default(),
        plan_confirm: PlanConfirm::parse(r.try_get("plan_confirm")?).unwrap_or_default(),
        interactive: r.try_get("interactive")?,
        hold_writes: r.try_get::<i64, _>("hold_writes")? != 0,
        guide: r.try_get::<i64, _>("guide")? != 0,
        guide_display: r.try_get::<Option<i64>, _>("guide_display")?.and_then(|d| u32::try_from(d).ok()),
        operate: r.try_get::<i64, _>("operate")? != 0,
        locale: r.try_get("locale")?,
        timezone: r.try_get("timezone")?,
        rating: r.try_get::<Option<i64>, _>("rating")?.and_then(|v| match v { 1 => Some(Rating::Up), -1 => Some(Rating::Down), _ => None }),
        import_attachments: r.try_get::<i64, _>("import_attachments")? != 0,
        private: r.try_get::<i64, _>("private")? != 0,
        created_at: to_dt(r.try_get("created_at")?),
        started_at: r.try_get::<Option<i64>, _>("started_at")?.map(to_dt),
        finished_at: r.try_get::<Option<i64>, _>("finished_at")?.map(to_dt),
    })
}

fn model_from_row(r: &SqliteRow) -> Result<ModelEntry> {
    Ok(ModelEntry {
        id: r.try_get("id")?,
        label: r.try_get("label")?,
        model: r.try_get("model")?,
        base_url: r.try_get("base_url")?,
        reasoning_levels: serde_json::from_str(r.try_get("reasoning_levels")?)?,
        default_reasoning: r.try_get("default_reasoning")?,
        multimodal: r.try_get("multimodal")?,
        video: r.try_get("video")?,
        max_tokens: u32::try_from(r.try_get::<i64, _>("max_tokens")?)
            .unwrap_or(crate::models::DEFAULT_MAX_TOKENS),
        context_window: r
            .try_get::<Option<i64>, _>("context_window")?
            .and_then(|w| u32::try_from(w).ok()),
        is_default: r.try_get("is_default")?,
        price: match (
            r.try_get::<Option<f64>, _>("price_input_usd_per_m")?,
            r.try_get::<Option<f64>, _>("price_output_usd_per_m")?,
        ) {
            (Some(input_usd_per_m), Some(output_usd_per_m)) => Some(crate::models::Price {
                input_usd_per_m,
                output_usd_per_m,
            }),
            _ => None,
        },
        position: r.try_get("position")?,
        listed_models: r
            .try_get::<Option<&str>, _>("listed_models")?
            .map(serde_json::from_str)
            .transpose()?,
        created_at: to_dt(r.try_get("created_at")?),
        updated_at: to_dt(r.try_get("updated_at")?),
    })
}

/// Why [`Store::insert_run`] did not create a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InsertRefused {
    /// The owner already has the maximum number of queued/running runs.
    TooManyActive,
    /// The parent doesn't exist or belongs to someone else.
    ParentNotFound,
    /// The parent is still queued or running.
    ParentActive,
    /// The parent was already continued by this run.
    ParentContinued(Uuid),
}

const HELD_COLS: &str =
    "id, run_id, call_id, tool, input, reason, why, status, edited, output, created_at, decided_at, server_id, definition_sha";

fn held_from_row(r: &SqliteRow) -> Result<HeldCall> {
    Ok(HeldCall {
        id: Uuid::parse_str(r.try_get::<&str, _>("id")?)?,
        run_id: Uuid::parse_str(r.try_get::<&str, _>("run_id")?)?,
        call_id: r.try_get("call_id")?,
        tool: r.try_get("tool")?,
        input: serde_json::from_str(r.try_get::<&str, _>("input")?)?,
        reason: r.try_get("reason")?,
        why: r.try_get("why")?,
        status: r.try_get("status")?,
        edited: r.try_get::<i64, _>("edited")? != 0,
        output: r.try_get("output")?,
        created_at: to_dt(r.try_get("created_at")?),
        decided_at: r.try_get::<Option<i64>, _>("decided_at")?.map(to_dt),
        server: r.try_get::<Option<String>, _>("server_id")?,
        definition_sha: r.try_get::<Option<String>, _>("definition_sha")?,
    })
}

fn notification_from_row(r: &SqliteRow) -> Result<Notification> {
    let status: &str = r.try_get("status")?;
    let status =
        RunStatus::parse(status).ok_or_else(|| anyhow!("unknown run status {status:?}"))?;
    Ok(Notification {
        id: r.try_get("id")?,
        kind: status
            .terminal_event()
            .ok_or_else(|| anyhow!("a notification for a run that is still {status:?}"))?,
        run_id: Uuid::parse_str(r.try_get::<&str, _>("run_id")?)?,
        seq: r.try_get("seq")?,
        status,
        stop_reason: r.try_get("stop_reason")?,
        error: r.try_get("error")?,
        parent_id: r
            .try_get::<Option<&str>, _>("parent_id")?
            .map(Uuid::parse_str)
            .transpose()?,
        finished_at: to_dt(r.try_get::<Option<i64>, _>("finished_at")?.unwrap_or_default()),
    })
}

/// A tool call made outside a run (see [`crate::polls`]).
#[derive(Debug, Clone)]
pub struct ToolCall {
    pub tool: String,
    pub started_at: DateTime<Utc>,
    pub duration_ms: u64,
    pub error: Option<String>,
}

/// A webhook call the worker has to make: the notification, where to POST it, and with what.
#[derive(Debug, Clone)]
pub struct Delivery {
    pub notification: Notification,
    pub url: String,
    pub secret: Option<String>,
    /// How many times it has been tried so far.
    pub attempts: i64,
}

/// What [`Store::finish_run`] wrote: the terminal event's seq and the notification's id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Finished {
    pub seq: i64,
    pub notification: i64,
    /// Whether the run has a webhook to deliver.
    pub callback: bool,
}

/// How a run ended, as written by [`Store::finish_run`].
pub struct Finish<'a> {
    pub status: RunStatus,
    pub final_text: Option<&'a str>,
    pub stop_reason: Option<&'a str>,
    pub error: Option<&'a str>,
    /// The terminal event (`run.completed` / `run.failed` / `run.cancelled`) to append atomically.
    pub event_kind: &'a str,
    pub event_data: Value,
}

/// The lowest version a downstream build's migration may have; cedar numbers its own below it.
pub const EXTENSION_MIGRATION_FLOOR: i64 = 1_000_000;

#[derive(Clone)]
pub struct Store {
    pool: SqlitePool,
}

impl Store {
    pub async fn connect(url: &str) -> Result<Self> {
        Self::connect_keyed(url, None, false).await
    }

    /// Open the database at `url`, encrypted under `key` if one is given. With `may_be_plain` (see
    /// [`cedar_vault::Vault::may_be_plain`]) a plain database is encrypted in place first, so
    /// turning encryption on is: make the key file, then open with its key. Without, a plain one
    /// is refused: it is not the one that was encrypted. Without a key an encrypted database is
    /// refused rather than misread.
    pub async fn connect_keyed(url: &str, key: Option<&cedar_vault::DbKey>, may_be_plain: bool) -> Result<Self> {
        use cedar_vault::db::{self, DbState};
        let opts = SqliteConnectOptions::from_str(url)
            .with_context(|| format!("invalid DATABASE_URL {url:?}"))?;
        let opts = match (key, db::db_path(url)?) {
            (Some(key), Some(path)) => {
                if db::db_state(&path)? == DbState::Plain {
                    anyhow::ensure!(
                        may_be_plain,
                        "{0} is not encrypted, but its key file says it was: somebody may have put another database \
                         in its place. Put the encrypted one back (from a backup, say). If you do want to use this \
                         one, move the key file {0}.keys away, start cedar and turn encryption on again",
                        path.display()
                    );
                    tracing::info!(database = %path.display(), "encrypting the database");
                    db::encrypt_file(&path, key).await?;
                }
                db::keyed(opts, key)
            }
            (Some(_), None) => anyhow::bail!("an in-memory database can't be encrypted"),
            (None, Some(path)) if db::db_state(&path)? == DbState::Encrypted => anyhow::bail!(
                "{} is encrypted, but its key file ({}.keys) is missing; put the key file back beside it",
                path.display(),
                path.display()
            ),
            (None, _) => opts,
        };
        let opts = opts
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .busy_timeout(Duration::from_secs(5))
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(8)
            .connect_with(opts)
            .await
            .context("opening database")?;
        Self::migrated(pool).await
    }

    /// Close every connection. Whatever still holds this store gets errors from then on; for a
    /// server that is about to restart itself.
    pub async fn close(&self) {
        // Longer than a statement waits for another one's lock (see `busy_timeout`).
        let open = cedar_vault::db::close(&self.pool, Duration::from_secs(10)).await;
        if open > 0 {
            tracing::warn!(connections = open, "the database is still in use at the restart");
        }
    }

    /// A private in-memory database (one connection, since each connection would get its own).
    pub async fn connect_memory() -> Result<Self> {
        let opts = SqliteConnectOptions::from_str("sqlite::memory:")?.foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .idle_timeout(None)
            .max_lifetime(None)
            .connect_with(opts)
            .await?;
        Self::migrated(pool).await
    }

    async fn migrated(pool: SqlitePool) -> Result<Self> {
        let mut migrator = sqlx::migrate!("./migrations");
        // Downstream builds keep their own migrations in the same table (see
        // [`Self::run_extension_migrations`]), so applied versions this list lacks are expected.
        migrator.set_ignore_missing(true);
        migrator.run(&pool).await.context("running migrations")?;
        Ok(Self { pool })
    }

    /// Apply a downstream build's migrations (e.g. `sqlx::migrate!("./migrations")` in its own
    /// crate) to this database. They share sqlx's bookkeeping table with cedar's, so every
    /// version must be at least [`EXTENSION_MIGRATION_FLOOR`]; cedar's own stay below it.
    /// Keep extension tables separate (a name prefix such as `ee_`) and never alter cedar's.
    pub async fn run_extension_migrations(
        &self,
        mut migrator: sqlx::migrate::Migrator,
    ) -> Result<()> {
        if let Some(m) = migrator
            .iter()
            .find(|m| m.version < EXTENSION_MIGRATION_FLOOR)
        {
            anyhow::bail!(
                "extension migration {} ({}) is numbered below {EXTENSION_MIGRATION_FLOOR}, the range cedar reserves for its own",
                m.version,
                m.description
            );
        }
        migrator.set_ignore_missing(true);
        migrator
            .run(&self.pool)
            .await
            .context("running extension migrations")
    }

    pub async fn ping(&self) -> Result<()> {
        sqlx::query("SELECT 1").execute(&self.pool).await?;
        Ok(())
    }

    // -- runs -------------------------------------------------------------------------------

    /// Insert a `queued` run unless `owner` already has `max_active` queued/running runs.
    /// Only for runs without a parent; see [`Store::insert_run`].
    pub async fn insert_run_limited(&self, new: &NewRun, max_active: i64) -> Result<Option<Run>> {
        Ok(self.insert_run(new, max_active).await?.ok())
    }

    /// Insert a `queued` run, checking the owner's active-run cap and, for a continuation, that the
    /// parent is theirs, finished, and not continued yet. A continuation gets a copy of the parent's
    /// conversation and reuses its workspace unless that has expired.
    ///
    /// Everything happens in one write transaction, so concurrent requests can't both slip past a
    /// check, and a workspace can't expire between being picked and being used.
    pub async fn insert_run(
        &self,
        new: &NewRun,
        max_active: i64,
    ) -> Result<Result<Run, InsertRefused>> {
        let id = Uuid::now_v7();
        let now = now_ms();
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;

        let active: i64 = sqlx::query(
            "SELECT COUNT(*) AS n FROM runs WHERE owner = ? AND status IN ('queued', 'running')",
        )
        .bind(&new.owner)
        .fetch_one(&mut *tx)
        .await?
        .try_get("n")?;
        if active >= max_active {
            return Ok(Err(InsertRefused::TooManyActive));
        }

        let mut workspace = None;
        // A continuation keeps its parent's webhook unless the request names one.
        let mut callback = (new.callback_url.clone(), new.callback_secret.clone());
        if let Some(parent_id) = new.parent_id {
            let parent = sqlx::query(
                "SELECT owner, status, workspace_id, callback_url, callback_secret FROM runs WHERE id = ?",
            )
                .bind(parent_id.to_string())
                .fetch_optional(&mut *tx)
                .await?;
            let Some(parent) =
                parent.filter(|p| p.try_get::<&str, _>("owner").ok() == Some(new.owner.as_str()))
            else {
                return Ok(Err(InsertRefused::ParentNotFound));
            };
            if matches!(parent.try_get::<&str, _>("status")?, "queued" | "running") {
                return Ok(Err(InsertRefused::ParentActive));
            }
            let child = sqlx::query("SELECT id FROM runs WHERE parent_id = ?")
                .bind(parent_id.to_string())
                .fetch_optional(&mut *tx)
                .await?;
            if let Some(child) = child {
                return Ok(Err(InsertRefused::ParentContinued(Uuid::parse_str(
                    child.try_get("id")?,
                )?)));
            }
            // A private run calls no webhook, not even the one its parent had.
            if callback.0.is_none() && !new.private {
                callback = (
                    parent.try_get("callback_url")?,
                    parent.try_get("callback_secret")?,
                );
            }
            let parent_ws: Option<String> = parent.try_get("workspace_id")?;
            if let Some(ws) = parent_ws {
                let reserved = sqlx::query(
                    "UPDATE workspaces SET last_used_at = ? WHERE id = ? AND expired_at IS NULL",
                )
                .bind(now)
                .bind(&ws)
                .execute(&mut *tx)
                .await?;
                if reserved.rows_affected() == 1 {
                    workspace = Some(Uuid::parse_str(&ws)?);
                }
            }
        }
        let reused = workspace.is_some();
        let workspace_id = match workspace {
            Some(ws) => ws,
            None => {
                sqlx::query("INSERT INTO workspaces (id, owner, created_at, last_used_at) VALUES (?, ?, ?, ?)")
                    .bind(id.to_string())
                    .bind(&new.owner)
                    .bind(now)
                    .bind(now)
                    .execute(&mut *tx)
                    .await?;
                id
            }
        };

        sqlx::query(
            "INSERT INTO runs (id, owner, status, prompt, system, model_id, model, reasoning, max_turns, \
             parent_id, workspace_id, workspace_reused, tools, skills, callback_url, callback_secret, plan, plan_confirm, interactive, hold_writes, guide, guide_display, operate, locale, timezone, import_attachments, model_auto, private, created_at) \
             VALUES (?, ?, 'queued', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id.to_string())
        .bind(&new.owner)
        .bind(&new.prompt)
        .bind(&new.system)
        .bind(&new.model_id)
        .bind(&new.model)
        .bind(&new.reasoning)
        .bind(new.max_turns as i64)
        .bind(new.parent_id.map(|p| p.to_string()))
        .bind(workspace_id.to_string())
        .bind(reused)
        .bind(new.tools.as_ref().map(serde_json::to_string).transpose()?)
        .bind((!new.skills.is_empty()).then(|| serde_json::to_string(&new.skills)).transpose()?)
        .bind(&callback.0)
        .bind(&callback.1)
        .bind(new.plan.as_str())
        .bind(new.plan_confirm.as_str())
        .bind(new.interactive)
        .bind(new.hold_writes as i64)
        .bind(new.guide as i64)
        .bind(new.guide_display.map(i64::from))
        .bind(new.operate as i64)
        .bind(&new.locale)
        .bind(&new.timezone)
        .bind(new.import_attachments as i64)
        .bind(new.model_auto as i64)
        .bind(new.private as i64)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        for (i, attachment) in new.attachments.iter().enumerate() {
            sqlx::query(
                "INSERT INTO run_attachments (run_id, seq, name, media_type, data) VALUES (?, ?, ?, ?, ?)",
            )
            .bind(id.to_string())
            .bind(i as i64 + 1)
            .bind(&attachment.name)
            .bind(&attachment.media_type)
            .bind(&attachment.data)
            .execute(&mut *tx)
            .await?;
        }
        if let Some(parent_id) = new.parent_id {
            sqlx::query("INSERT INTO messages (run_id, seq, role, content) SELECT ?, seq, role, content FROM messages WHERE run_id = ?")
                .bind(id.to_string())
                .bind(parent_id.to_string())
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(Ok(self.get_run(id).await?.ok_or_else(|| {
            anyhow!("run {id} vanished after insert")
        })?))
    }

    /// For modules that keep their own tables (see `secrets`), and a downstream build's.
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Whose the run `id` is.
    pub async fn run_owner(&self, id: Uuid) -> Result<Option<String>> {
        let row: Option<(String,)> = sqlx::query_as("SELECT owner FROM runs WHERE id = ?")
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|(owner,)| owner))
    }

    pub async fn get_run(&self, id: Uuid) -> Result<Option<Run>> {
        let row = sqlx::query(&format!("SELECT {RUN_COLS} FROM runs WHERE id = ?"))
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(run_from_row).transpose()
    }

    /// Newest first (ids are UUIDv7, so id order is creation order). `before` is an exclusive cursor.
    pub async fn list_runs(
        &self,
        owner: &str,
        status: Option<RunStatus>,
        before: Option<Uuid>,
        limit: u32,
    ) -> Result<Vec<Run>> {
        let rows = sqlx::query(&format!(
            "SELECT {RUN_COLS} FROM runs WHERE owner = ?1 \
             AND (?2 IS NULL OR status = ?2) AND (?3 IS NULL OR id < ?3) \
             ORDER BY id DESC LIMIT ?4"
        ))
        .bind(owner)
        .bind(status.map(|s| s.as_str()))
        .bind(before.map(|b| b.to_string()))
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(run_from_row).collect()
    }

    pub async fn mark_running(&self, id: Uuid) -> Result<()> {
        sqlx::query(
            "UPDATE runs SET status = 'running', started_at = ? WHERE id = ? AND status = 'queued'",
        )
        .bind(now_ms())
        .bind(id.to_string())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Record that a model turn finished: the turn counter and token usage.
    /// Whether `owner` has said to always allow every one of `scopes` for `rule`.
    pub async fn granted(&self, owner: &str, rule: &str, scopes: &[String]) -> Result<bool> {
        if scopes.is_empty() {
            return Ok(false);
        }
        for scope in scopes {
            let row = sqlx::query(
                "SELECT 1 FROM approval_grants WHERE owner = ? AND rule = ? AND scope = ?",
            )
            .bind(owner)
            .bind(rule)
            .bind(scope)
            .fetch_optional(&self.pool)
            .await?;
            if row.is_none() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Everything `owner` always allows for `rule`, oldest first.
    /// The skills `owner` switched off (see [`crate::skills`]).
    pub async fn skills_off(&self, owner: &str) -> Result<std::collections::HashSet<String>> {
        let rows: Vec<(String,)> = sqlx::query_as("SELECT name FROM skills_off WHERE owner = ?")
            .bind(owner)
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.into_iter().map(|(name,)| name).collect())
    }

    /// Switch the skill `name` on or off for `owner`.
    pub async fn set_skill_on(&self, owner: &str, name: &str, on: bool) -> Result<()> {
        if on {
            sqlx::query("DELETE FROM skills_off WHERE owner = ? AND name = ?")
                .bind(owner)
                .bind(name)
                .execute(&self.pool)
                .await?;
        } else {
            sqlx::query("INSERT OR IGNORE INTO skills_off (owner, name, created_at) VALUES (?, ?, ?)")
                .bind(owner)
                .bind(name)
                .bind(now_ms())
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    /// The tools `owner` switched off (Settings -> External requests).
    pub async fn tools_off(&self, owner: &str) -> Result<std::collections::HashSet<String>> {
        let rows: Vec<(String,)> = sqlx::query_as("SELECT name FROM tools_off WHERE owner = ?")
            .bind(owner)
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.into_iter().map(|(name,)| name).collect())
    }

    /// Switch the tool `name` off or back on for `owner`.
    pub async fn set_tool_off(&self, owner: &str, name: &str, off: bool) -> Result<()> {
        if off {
            sqlx::query("INSERT OR IGNORE INTO tools_off (owner, name, created_at) VALUES (?, ?, ?)")
                .bind(owner)
                .bind(name)
                .bind(now_ms())
                .execute(&self.pool)
                .await?;
        } else {
            sqlx::query("DELETE FROM tools_off WHERE owner = ? AND name = ?")
                .bind(owner)
                .bind(name)
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    /// Keep the record of a request to an outside API, and drop those older than `keep`.
    pub async fn insert_egress_call(&self, call: &cedar_egress::Call, keep: std::time::Duration) -> Result<()> {
        sqlx::query(
            "INSERT INTO egress_calls (owner, run_id, tool, api, host, method, url, request, status, response, error, started_at, duration_ms) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&call.owner)
        .bind(&call.run_id)
        .bind(&call.tool)
        .bind(&call.api)
        .bind(&call.host)
        .bind(&call.method)
        .bind(&call.url)
        .bind(&call.request)
        .bind(call.status.map(i64::from))
        .bind(&call.response)
        .bind(&call.error)
        .bind(call.started_at)
        .bind(call.duration_ms)
        .execute(&self.pool)
        .await?;
        sqlx::query("DELETE FROM egress_calls WHERE started_at < ?")
            .bind(call.started_at - keep.as_millis() as i64)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// An owner's requests to outside APIs, newest first: at most `limit`, those that started
    /// before `before` (unix milliseconds) when given. Each with its row id.
    pub async fn list_egress_calls(&self, owner: &str, before: Option<i64>, limit: u32) -> Result<Vec<(i64, cedar_egress::Call)>> {
        let rows = sqlx::query(
            "SELECT id, owner, run_id, tool, api, host, method, url, request, status, response, error, started_at, duration_ms \
             FROM egress_calls WHERE owner = ? AND started_at < ? ORDER BY started_at DESC, id DESC LIMIT ?",
        )
        .bind(owner)
        .bind(before.unwrap_or(i64::MAX))
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                Ok((
                    r.try_get("id")?,
                    cedar_egress::Call {
                        owner: r.try_get("owner")?,
                        run_id: r.try_get("run_id")?,
                        tool: r.try_get("tool")?,
                        api: r.try_get("api")?,
                        host: r.try_get("host")?,
                        method: r.try_get("method")?,
                        url: r.try_get("url")?,
                        request: r.try_get("request")?,
                        status: r.try_get::<Option<i64>, _>("status")?.map(|s| s as u16),
                        response: r.try_get("response")?,
                        error: r.try_get("error")?,
                        started_at: r.try_get("started_at")?,
                        duration_ms: r.try_get("duration_ms")?,
                    },
                ))
            })
            .collect()
    }

    /// Forget an owner's requests to outside APIs; how many there were.
    pub async fn clear_egress_calls(&self, owner: &str) -> Result<u64> {
        Ok(sqlx::query("DELETE FROM egress_calls WHERE owner = ?").bind(owner).execute(&self.pool).await?.rows_affected())
    }

    pub async fn grants(&self, owner: &str, rule: &str) -> Result<Vec<String>> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT scope FROM approval_grants WHERE owner = ? AND rule = ? ORDER BY created_at, scope",
        )
        .bind(owner)
        .bind(rule)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|(scope,)| scope).collect())
    }

    /// Remember that `owner` always allows `scopes` for `rule`.
    pub async fn grant(&self, owner: &str, rule: &str, scopes: &[String]) -> Result<()> {
        for scope in scopes {
            sqlx::query(
                "INSERT OR IGNORE INTO approval_grants (owner, rule, scope, created_at) VALUES (?, ?, ?, ?)",
            )
            .bind(owner)
            .bind(rule)
            .bind(scope)
            .bind(now_ms())
            .execute(&self.pool)
            .await?;
        }
        Ok(())
    }

    /// How often `owner` plainly allowed every one of `scopes` for `rule` since they last
    /// declined one: the lowest of their counts, 0 for no scopes.
    pub async fn allow_count(&self, owner: &str, rule: &str, scopes: &[String]) -> Result<u32> {
        let mut least: Option<i64> = None;
        for scope in scopes {
            let n: Option<i64> = sqlx::query_scalar(
                "SELECT allows FROM approval_counts WHERE owner = ? AND rule = ? AND scope = ?",
            )
            .bind(owner)
            .bind(rule)
            .bind(scope)
            .fetch_optional(&self.pool)
            .await?;
            let n = n.unwrap_or(0);
            least = Some(least.map_or(n, |l| l.min(n)));
        }
        Ok(least.unwrap_or(0).max(0) as u32)
    }

    /// Count one plain "allow" of `scopes` for `rule`.
    pub async fn count_allow(&self, owner: &str, rule: &str, scopes: &[String]) -> Result<()> {
        for scope in scopes {
            sqlx::query(
                "INSERT INTO approval_counts (owner, rule, scope, allows, updated_at) VALUES (?, ?, ?, 1, ?) \
                 ON CONFLICT (owner, rule, scope) DO UPDATE SET allows = allows + 1, updated_at = excluded.updated_at",
            )
            .bind(owner)
            .bind(rule)
            .bind(scope)
            .bind(now_ms())
            .execute(&self.pool)
            .await?;
        }
        Ok(())
    }

    /// Forget how often `scopes` were allowed for `rule`: the owner declined one, or always
    /// allows them now.
    pub async fn reset_allow_counts(&self, owner: &str, rule: &str, scopes: &[String]) -> Result<()> {
        for scope in scopes {
            sqlx::query("DELETE FROM approval_counts WHERE owner = ? AND rule = ? AND scope = ?")
                .bind(owner)
                .bind(rule)
                .bind(scope)
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    // -- held calls (the outbox) --------------------------------------------------------------

    /// Keep a call for its owner to decide about. The same call (tool and input) already
    /// waiting for the same run is returned instead of kept twice.
    #[allow(clippy::too_many_arguments)]
    pub async fn hold_call(
        &self,
        run_id: Uuid,
        owner: &str,
        call_id: &str,
        tool: &str,
        input: &Value,
        reason: &str,
        why: &str,
        origin: Option<(&str, &str)>,
    ) -> Result<HeldCall> {
        let input = serde_json::to_string(input)?;
        let waiting: Option<String> = sqlx::query_scalar(
            "SELECT id FROM held_calls WHERE run_id = ? AND tool = ? AND input = ? AND status = 'pending'",
        )
        .bind(run_id.to_string())
        .bind(tool)
        .bind(&input)
        .fetch_optional(&self.pool)
        .await?;
        let id = match waiting {
            Some(id) => Uuid::parse_str(&id)?,
            None => {
                let id = Uuid::now_v7();
                sqlx::query(
                    "INSERT INTO held_calls (id, run_id, owner, call_id, tool, input, reason, why, status, created_at, server_id, definition_sha) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'pending', ?, ?, ?)",
                )
                .bind(id.to_string())
                .bind(run_id.to_string())
                .bind(owner)
                .bind(call_id)
                .bind(tool)
                .bind(&input)
                .bind(reason)
                .bind(why)
                .bind(now_ms())
                .bind(origin.map(|o| o.0))
                .bind(origin.map(|o| o.1))
                .execute(&self.pool)
                .await?;
                id
            }
        };
        self.get_held(owner, id)
            .await?
            .ok_or_else(|| anyhow!("held call {id} vanished after insert"))
    }

    /// One of `owner`'s held calls.
    pub async fn get_held(&self, owner: &str, id: Uuid) -> Result<Option<HeldCall>> {
        let row = sqlx::query(&format!("SELECT {HELD_COLS} FROM held_calls WHERE id = ? AND owner = ?"))
            .bind(id.to_string())
            .bind(owner)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(held_from_row).transpose()
    }

    /// `owner`'s held calls, newest first: all of them, or those in `status`, or of one run.
    pub async fn list_held(
        &self,
        owner: &str,
        status: Option<&str>,
        run_id: Option<Uuid>,
        limit: u32,
    ) -> Result<Vec<HeldCall>> {
        let rows = sqlx::query(&format!(
            "SELECT {HELD_COLS} FROM held_calls WHERE owner = ?1 AND (?2 IS NULL OR status = ?2) \
             AND (?3 IS NULL OR run_id = ?3) ORDER BY created_at DESC, id DESC LIMIT ?4"
        ))
        .bind(owner)
        .bind(status)
        .bind(run_id.map(|r| r.to_string()))
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(held_from_row).collect()
    }

    /// How many calls a run has had held so far, whatever became of them.
    pub async fn count_held(&self, run_id: Uuid) -> Result<i64> {
        Ok(sqlx::query_scalar("SELECT COUNT(*) FROM held_calls WHERE run_id = ?")
            .bind(run_id.to_string())
            .fetch_one(&self.pool)
            .await?)
    }

    /// Take a held call to send it: only one that is waiting, or failed before, and only once
    /// at a time. False if it is being sent, was sent or was discarded.
    pub async fn claim_held(&self, owner: &str, id: Uuid) -> Result<bool> {
        let done = sqlx::query(
            "UPDATE held_calls SET status = 'sending' WHERE id = ? AND owner = ? AND status IN ('pending', 'failed', 'unknown')",
        )
        .bind(id.to_string())
        .bind(owner)
        .execute(&self.pool)
        .await?;
        Ok(done.rows_affected() == 1)
    }

    /// What became of a claimed call: `sent`, `failed` or `unknown`, with the input it was made with and
    /// what the tool said.
    pub async fn settle_held(&self, id: Uuid, status: &str, input: &Value, edited: bool, output: &str) -> Result<()> {
        sqlx::query(
            "UPDATE held_calls SET status = ?, input = ?, edited = ?, output = ?, decided_at = ? WHERE id = ? AND status = 'sending'",
        )
        .bind(status)
        .bind(serde_json::to_string(input)?)
        .bind(edited as i64)
        .bind(output)
        .bind(now_ms())
        .bind(id.to_string())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Drop a held call without making it. False unless it was waiting, had failed, or its
    /// outcome is unknown.
    pub async fn discard_held(&self, owner: &str, id: Uuid) -> Result<bool> {
        let done = sqlx::query(
            "UPDATE held_calls SET status = 'discarded', decided_at = ? WHERE id = ? AND owner = ? AND status IN ('pending', 'failed', 'unknown')",
        )
        .bind(now_ms())
        .bind(id.to_string())
        .bind(owner)
        .execute(&self.pool)
        .await?;
        Ok(done.rows_affected() == 1)
    }

    /// Calls that were being sent when cedar stopped: whether they went out is unknown, so they
    /// are marked failed with a note saying so (`unknown` for an MCP server's tool, which then
    /// needs `force` to be sent again), and the owner decides. Returns how many.
    pub async fn fail_interrupted_held(&self) -> Result<u64> {
        let done = sqlx::query(
            "UPDATE held_calls SET status = CASE WHEN server_id IS NULL THEN 'failed' ELSE 'unknown' END, decided_at = ?, output = ? WHERE status = 'sending'",
        )
        .bind(now_ms())
        .bind("cedar stopped while this was being sent, so it may or may not have gone out. Check before sending it again.")
        .execute(&self.pool)
        .await?;
        Ok(done.rows_affected())
    }

    /// The model a run with `model_auto` goes on with (see [`crate::routing`]), and the
    /// reasoning level it is sent.
    pub async fn set_run_model(&self, id: Uuid, model_id: &str, model: &str, reasoning: Option<&str>) -> Result<()> {
        sqlx::query("UPDATE runs SET model_id = ?, model = ?, reasoning = ? WHERE id = ?")
            .bind(model_id)
            .bind(model)
            .bind(reasoning)
            .bind(id.to_string())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Count a model call. Calls outside the turns (the plan, the memory notes) are turn 0 and only
    /// add their tokens.
    pub async fn record_turn(&self, id: Uuid, turns: u32, usage: Usage) -> Result<()> {
        sqlx::query(
            "UPDATE runs SET turns = MAX(turns, ?), input_tokens = input_tokens + ?, output_tokens = output_tokens + ? WHERE id = ?",
        )
        .bind(turns as i64)
        .bind(usage.input_tokens as i64)
        .bind(usage.output_tokens as i64)
        .bind(id.to_string())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Move a queued/running run to a terminal state, append its terminal event and queue its
    /// notification, atomically. Returns `None` if the run was already terminal (so finishing
    /// twice is a no-op).
    /// The user's verdict on a finished run; `None` clears it.
    pub async fn set_run_rating(&self, id: Uuid, rating: Option<Rating>) -> Result<()> {
        sqlx::query("UPDATE runs SET rating = ? WHERE id = ?")
            .bind(rating.map(|r| match r { Rating::Up => 1i64, Rating::Down => -1 }))
            .bind(id.to_string())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn finish_run(&self, id: Uuid, f: Finish<'_>) -> Result<Option<Finished>> {
        let now = now_ms();
        let mut tx = self.pool.begin().await?;
        let row = sqlx::query(
            "UPDATE runs SET status = ?, final_text = ?, stop_reason = ?, error = ?, finished_at = ? \
             WHERE id = ? AND status IN ('queued', 'running') RETURNING owner, callback_url",
        )
        .bind(f.status.as_str())
        .bind(f.final_text)
        .bind(f.stop_reason)
        .bind(f.error)
        .bind(now)
        .bind(id.to_string())
        .fetch_optional(&mut *tx)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let owner: String = row.try_get("owner")?;
        let callback_url: Option<String> = row.try_get("callback_url")?;
        // The idle clock for the workspace starts when its run ends.
        sqlx::query("UPDATE workspaces SET last_used_at = ? WHERE id = (SELECT workspace_id FROM runs WHERE id = ?)")
            .bind(now)
            .bind(id.to_string())
            .execute(&mut *tx)
            .await?;
        let seq = insert_event(&mut tx, id, f.event_kind, &f.event_data).await?;
        // The notification feeds the owner's event stream, and the webhook worker if there is a
        // callback: due right away.
        let notification: i64 = sqlx::query_scalar(
            "INSERT INTO run_notifications (run_id, owner, seq, callback_url, next_attempt_at, created_at) \
             VALUES (?, ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(id.to_string())
        .bind(&owner)
        .bind(seq)
        .bind(&callback_url)
        .bind(callback_url.as_ref().map(|_| now))
        .bind(now)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Some(Finished {
            seq,
            notification,
            callback: callback_url.is_some(),
        }))
    }

    // -- notifications ----------------------------------------------------------------------

    /// An owner's notifications with `id > after`, oldest first. Deleted runs' are gone. With
    /// `users`, those of every user a service key acted for as well: their owner is a UUID
    /// (36 characters), where a key's is its 16-character hash.
    pub async fn notifications_after(
        &self,
        owner: &str,
        users: bool,
        after: i64,
        limit: u32,
    ) -> Result<Vec<Notification>> {
        let rows = sqlx::query(&format!(
            "SELECT {NOTIFICATION_COLS} FROM run_notifications n JOIN runs r ON r.id = n.run_id \
             WHERE (n.owner = ? OR (? AND length(n.owner) = 36)) AND n.id > ? ORDER BY n.id LIMIT ?"
        ))
        .bind(owner)
        .bind(users)
        .bind(after)
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(notification_from_row).collect()
    }

    /// Webhook calls whose time has come, oldest first.
    pub async fn due_deliveries(&self, limit: u32) -> Result<Vec<Delivery>> {
        let rows = sqlx::query(&format!(
            "SELECT {NOTIFICATION_COLS}, n.callback_url, n.attempts, r.callback_secret \
             FROM run_notifications n JOIN runs r ON r.id = n.run_id \
             WHERE n.next_attempt_at IS NOT NULL AND n.next_attempt_at <= ? ORDER BY n.next_attempt_at, n.id LIMIT ?"
        ))
        .bind(now_ms())
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                Ok(Delivery {
                    notification: notification_from_row(r)?,
                    url: r.try_get("callback_url")?,
                    secret: r.try_get("callback_secret")?,
                    attempts: r.try_get("attempts")?,
                })
            })
            .collect()
    }

    /// When the next webhook call is due, if any is pending.
    pub async fn next_delivery_at(&self) -> Result<Option<DateTime<Utc>>> {
        let at: Option<i64> =
            sqlx::query_scalar("SELECT MIN(next_attempt_at) FROM run_notifications")
                .fetch_one(&self.pool)
                .await?;
        Ok(at.map(to_dt))
    }

    /// Record a webhook call: delivered, or failed with `error` and tried again at `retry_at`
    /// (`None` gives up).
    pub async fn record_delivery(
        &self,
        id: i64,
        outcome: Result<(), (String, Option<DateTime<Utc>>)>,
    ) -> Result<()> {
        match outcome {
            Ok(()) => {
                sqlx::query(
                    "UPDATE run_notifications SET attempts = attempts + 1, delivered_at = ?, \
                     next_attempt_at = NULL, last_error = NULL WHERE id = ?",
                )
                .bind(now_ms())
                .bind(id)
                .execute(&self.pool)
                .await?;
            }
            Err((error, retry_at)) => {
                sqlx::query(
                    "UPDATE run_notifications SET attempts = attempts + 1, next_attempt_at = ?, \
                     last_error = ? WHERE id = ?",
                )
                .bind(retry_at.map(|t| t.timestamp_millis()))
                .bind(error)
                .bind(id)
                .execute(&self.pool)
                .await?;
            }
        }
        Ok(())
    }

    /// How a run's webhook delivery stands, for tests and diagnostics:
    /// `(attempts, delivered_at, last_error)`; `None` for a run without a notification.
    pub async fn delivery_status(
        &self,
        run_id: Uuid,
    ) -> Result<Option<(i64, Option<DateTime<Utc>>, Option<String>)>> {
        let row = sqlx::query(
            "SELECT attempts, delivered_at, last_error FROM run_notifications WHERE run_id = ?",
        )
        .bind(run_id.to_string())
        .fetch_optional(&self.pool)
        .await?;
        row.map(|r| {
            Ok((
                r.try_get("attempts")?,
                r.try_get::<Option<i64>, _>("delivered_at")?.map(to_dt),
                r.try_get("last_error")?,
            ))
        })
        .transpose()
    }

    /// Runs left `queued`/`running` by a previous process can never finish; mark them failed.
    pub async fn fail_orphans(&self) -> Result<Vec<Uuid>> {
        let rows = sqlx::query("SELECT id FROM runs WHERE status IN ('queued', 'running')")
            .fetch_all(&self.pool)
            .await?;
        let mut failed = Vec::new();
        for row in rows {
            let id = Uuid::parse_str(row.try_get::<&str, _>("id")?)?;
            let msg = "server restarted before the run finished";
            let done = self
                .finish_run(
                    id,
                    Finish {
                        status: RunStatus::Failed,
                        final_text: None,
                        stop_reason: None,
                        error: Some(msg),
                        event_kind: event::RUN_FAILED,
                        event_data: json!({ "error": msg }),
                    },
                )
                .await?;
            if done.is_some() {
                failed.push(id);
            }
        }
        Ok(failed)
    }

    pub async fn count_active(&self, owner: &str) -> Result<i64> {
        let row = sqlx::query(
            "SELECT COUNT(*) AS n FROM runs WHERE owner = ? AND status IN ('queued', 'running')",
        )
        .bind(owner)
        .fetch_one(&self.pool)
        .await?;
        Ok(row.try_get("n")?)
    }

    /// Delete a run (and, by cascade, its messages and events) if it is terminal.
    pub async fn delete_finished_run(&self, id: Uuid) -> Result<bool> {
        let res =
            sqlx::query("DELETE FROM runs WHERE id = ? AND status NOT IN ('queued', 'running')")
                .bind(id.to_string())
                .execute(&self.pool)
                .await?;
        Ok(res.rows_affected() == 1)
    }

    // -- workspaces -------------------------------------------------------------------------

    /// Whether `id` is a run's or a workspace's here, expired or not (see [`crate::instance`]).
    pub async fn knows_run_or_workspace(&self, id: Uuid) -> Result<bool> {
        Ok(sqlx::query("SELECT 1 FROM runs WHERE id = ?1 UNION ALL SELECT 1 FROM workspaces WHERE id = ?1 LIMIT 1")
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await?
            .is_some())
    }

    /// Whether a run's id, without its dashes, ends in the 16 hex digits `end`.
    pub async fn knows_run_ending(&self, end: &str) -> Result<bool> {
        Ok(sqlx::query("SELECT 1 FROM runs WHERE substr(replace(id, '-', ''), 17) = ? LIMIT 1")
            .bind(end)
            .fetch_optional(&self.pool)
            .await?
            .is_some())
    }

    /// Forget a workspace no run refers to any more. Returns true if the caller should remove its
    /// volume. Once a workspace has no runs, nothing can continue into it, so this can't race.
    pub async fn release_workspace_if_unused(&self, workspace_id: Uuid) -> Result<bool> {
        let res = sqlx::query("DELETE FROM workspaces WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM runs WHERE workspace_id = ?1)")
            .bind(workspace_id.to_string())
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() == 1)
    }

    /// Mark workspaces idle since before `cutoff` (and with no active run) as expired and return
    /// them, so their volumes can be removed. Marking first means a continuation can no longer pick
    /// them up while the volume is being deleted.
    pub async fn expire_idle_workspaces(&self, cutoff: DateTime<Utc>) -> Result<Vec<Uuid>> {
        let rows = sqlx::query(
            "UPDATE workspaces SET expired_at = ?1 WHERE expired_at IS NULL AND last_used_at < ?2 \
             AND NOT EXISTS (SELECT 1 FROM runs WHERE runs.workspace_id = workspaces.id AND status IN ('queued', 'running')) \
             RETURNING id",
        )
        .bind(now_ms())
        .bind(cutoff.timestamp_millis())
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| Ok(Uuid::parse_str(r.try_get("id")?)?))
            .collect()
    }

    /// Does this workspace still have its files (exists and hasn't expired)?
    pub async fn workspace_is_live(&self, workspace_id: Uuid) -> Result<bool> {
        let row = sqlx::query("SELECT 1 FROM workspaces WHERE id = ? AND expired_at IS NULL")
            .bind(workspace_id.to_string())
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.is_some())
    }

    /// Workspaces whose volumes should exist.
    pub async fn live_workspaces(&self) -> Result<Vec<Uuid>> {
        let rows = sqlx::query("SELECT id FROM workspaces WHERE expired_at IS NULL")
            .fetch_all(&self.pool)
            .await?;
        rows.iter()
            .map(|r| Ok(Uuid::parse_str(r.try_get("id")?)?))
            .collect()
    }

    // -- events -----------------------------------------------------------------------------

    /// Append an event and return its per-run sequence number.
    pub async fn append_event(&self, run_id: Uuid, kind: &str, data: &Value) -> Result<i64> {
        let mut conn = self.pool.acquire().await?;
        insert_event(&mut conn, run_id, kind, data).await
    }

    pub async fn events_after(&self, run_id: Uuid, after: i64, limit: u32) -> Result<Vec<Event>> {
        let rows = sqlx::query(
            "SELECT seq, type, data, created_at FROM events WHERE run_id = ? AND seq > ? ORDER BY seq LIMIT ?",
        )
        .bind(run_id.to_string())
        .bind(after)
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                Ok(Event {
                    seq: r.try_get("seq")?,
                    kind: r.try_get("type")?,
                    data: serde_json::from_str(r.try_get::<&str, _>("data")?)?,
                    created_at: to_dt(r.try_get("created_at")?),
                })
            })
            .collect()
    }

    // -- messages ---------------------------------------------------------------------------

    pub async fn append_message(&self, run_id: Uuid, role: &str, content: &Value) -> Result<i64> {
        let row = sqlx::query(
            "INSERT INTO messages (run_id, seq, role, content) \
             SELECT ?1, COALESCE(MAX(seq), 0) + 1, ?2, ?3 FROM messages WHERE run_id = ?1 RETURNING seq",
        )
        .bind(run_id.to_string())
        .bind(role)
        .bind(serde_json::to_string(content)?)
        .fetch_one(&self.pool)
        .await?;
        Ok(row.try_get("seq")?)
    }

    /// The files sent with the run's prompt, in the order they were given.
    pub async fn list_attachments(&self, run_id: Uuid) -> Result<Vec<Attachment>> {
        let rows = sqlx::query(
            "SELECT name, media_type, data FROM run_attachments WHERE run_id = ? ORDER BY seq",
        )
        .bind(run_id.to_string())
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                Ok(Attachment {
                    name: r.try_get("name")?,
                    media_type: r.try_get("media_type")?,
                    data: r.try_get("data")?,
                })
            })
            .collect()
    }

    pub async fn list_messages(&self, run_id: Uuid) -> Result<Vec<StoredMessage>> {
        let rows =
            sqlx::query("SELECT seq, role, content FROM messages WHERE run_id = ? ORDER BY seq")
                .bind(run_id.to_string())
                .fetch_all(&self.pool)
                .await?;
        rows.iter()
            .map(|r| {
                Ok(StoredMessage {
                    seq: r.try_get("seq")?,
                    role: r.try_get("role")?,
                    content: serde_json::from_str(r.try_get::<&str, _>("content")?)?,
                })
            })
            .collect()
    }

    // -- traces -----------------------------------------------------------------------------

    /// Keep the system prompt and tool definitions the run's agent calls are sent.
    pub async fn record_sent_prompt(
        &self,
        run_id: Uuid,
        system: &str,
        tools: &[Value],
    ) -> Result<()> {
        sqlx::query("UPDATE runs SET sent_system = ?, sent_tools = ? WHERE id = ?")
            .bind(system)
            .bind(serde_json::to_string(tools)?)
            .bind(run_id.to_string())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// The system prompt and tool definitions kept by [`Store::record_sent_prompt`], if any.
    pub async fn sent_prompt(&self, run_id: Uuid) -> Result<(Option<String>, Option<Value>)> {
        let row = sqlx::query("SELECT sent_system, sent_tools FROM runs WHERE id = ?")
            .bind(run_id.to_string())
            .fetch_optional(&self.pool)
            .await?;
        let Some(row) = row else {
            return Ok((None, None));
        };
        let tools = row
            .try_get::<Option<&str>, _>("sent_tools")?
            .map(serde_json::from_str)
            .transpose()?;
        Ok((row.try_get("sent_system")?, tools))
    }

    /// Record one call to the model and return its per-run sequence number.
    pub async fn record_llm_call(&self, run_id: Uuid, call: &NewCall<'_>) -> Result<i64> {
        let row = sqlx::query(
            "INSERT INTO llm_calls (run_id, seq, turn, purpose, request, response, error, started_at, duration_ms) \
             SELECT ?1, COALESCE(MAX(seq), 0) + 1, ?2, ?3, ?4, ?5, ?6, ?7, ?8 FROM llm_calls WHERE run_id = ?1 RETURNING seq",
        )
        .bind(run_id.to_string())
        .bind(call.turn as i64)
        .bind(call.purpose)
        .bind(serde_json::to_string(&call.request)?)
        .bind(call.response.as_ref().map(serde_json::to_string).transpose()?)
        .bind(call.error.as_deref())
        .bind(call.started_at.timestamp_millis())
        .bind(call.duration_ms as i64)
        .fetch_one(&self.pool)
        .await?;
        Ok(row.try_get("seq")?)
    }

    /// Record one tool call made outside a run (see [`crate::polls`]), and drop the records
    /// older than `keep`.
    pub async fn record_tool_call(
        &self,
        owner: &str,
        tool: &str,
        started_at: DateTime<Utc>,
        duration: std::time::Duration,
        error: Option<&str>,
        keep: std::time::Duration,
    ) -> Result<()> {
        let started = started_at.timestamp_millis();
        sqlx::query(
            "INSERT INTO tool_calls (owner, tool, started_at, duration_ms, error) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(owner)
        .bind(tool)
        .bind(started)
        .bind(duration.as_millis() as i64)
        .bind(error)
        .execute(&self.pool)
        .await?;
        sqlx::query("DELETE FROM tool_calls WHERE started_at < ?")
            .bind(started - keep.as_millis() as i64)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// An owner's latest tool calls outside a run, newest first.
    pub async fn list_tool_calls(&self, owner: &str, limit: u32) -> Result<Vec<ToolCall>> {
        let rows = sqlx::query(
            "SELECT tool, started_at, duration_ms, error FROM tool_calls WHERE owner = ? \
             ORDER BY id DESC LIMIT ?",
        )
        .bind(owner)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                Ok(ToolCall {
                    tool: r.try_get("tool")?,
                    started_at: to_dt(r.try_get("started_at")?),
                    duration_ms: r.try_get::<i64, _>("duration_ms")? as u64,
                    error: r.try_get("error")?,
                })
            })
            .collect()
    }

    pub async fn list_llm_calls(&self, run_id: Uuid) -> Result<Vec<LlmCall>> {
        let rows = sqlx::query(
            "SELECT seq, turn, purpose, request, response, error, started_at, duration_ms \
             FROM llm_calls WHERE run_id = ? ORDER BY seq",
        )
        .bind(run_id.to_string())
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|r| {
                Ok(LlmCall {
                    seq: r.try_get("seq")?,
                    turn: r.try_get::<i64, _>("turn")? as u32,
                    purpose: r.try_get("purpose")?,
                    request: serde_json::from_str(r.try_get::<&str, _>("request")?)?,
                    response: r
                        .try_get::<Option<&str>, _>("response")?
                        .map(serde_json::from_str)
                        .transpose()?,
                    error: r.try_get("error")?,
                    started_at: to_dt(r.try_get("started_at")?),
                    duration_ms: r.try_get::<i64, _>("duration_ms")? as u64,
                })
            })
            .collect()
    }

    // -- the model registry ------------------------------------------------------------------

    /// Every registered model, in picker order.
    pub async fn list_models(&self) -> Result<Vec<ModelEntry>> {
        let rows = sqlx::query(&format!(
            "SELECT {MODEL_COLS} FROM models ORDER BY position, id"
        ))
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(model_from_row).collect()
    }

    pub async fn get_model(&self, id: &str) -> Result<Option<ModelEntry>> {
        let row = sqlx::query(&format!("SELECT {MODEL_COLS} FROM models WHERE id = ?"))
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(model_from_row).transpose()
    }

    /// Add or replace a model. A new entry goes last; an existing one keeps its place and its
    /// creation time. Exactly one entry is the default afterwards: this one if `is_default` is
    /// set or it is the only entry, else the one that was.
    pub async fn upsert_model(&self, entry: &ModelEntry) -> Result<ModelEntry> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let now = now_ms();
        let existing = sqlx::query("SELECT position, created_at FROM models WHERE id = ?")
            .bind(&entry.id)
            .fetch_optional(&mut *tx)
            .await?;
        let (position, created_at) = match existing {
            Some(r) => (
                r.try_get::<i64, _>("position")?,
                r.try_get::<i64, _>("created_at")?,
            ),
            None => {
                let next: i64 =
                    sqlx::query_scalar("SELECT COALESCE(MAX(position), 0) + 1 FROM models")
                        .fetch_one(&mut *tx)
                        .await?;
                (next, now)
            }
        };
        let others: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM models WHERE id != ?")
            .bind(&entry.id)
            .fetch_one(&mut *tx)
            .await?;
        let is_default = entry.is_default || others == 0;
        if is_default {
            sqlx::query("UPDATE models SET is_default = 0")
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query(
            "INSERT INTO models (id, label, model, base_url, reasoning_levels, default_reasoning, \
             multimodal, video, max_tokens, context_window, is_default, price_input_usd_per_m, price_output_usd_per_m, \
             position, listed_models, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT (id) DO UPDATE SET label = excluded.label, model = excluded.model, \
             base_url = excluded.base_url, reasoning_levels = excluded.reasoning_levels, \
             default_reasoning = excluded.default_reasoning, multimodal = excluded.multimodal, video = excluded.video, \
             max_tokens = excluded.max_tokens, context_window = excluded.context_window, is_default = excluded.is_default, price_input_usd_per_m = excluded.price_input_usd_per_m, \
             price_output_usd_per_m = excluded.price_output_usd_per_m, listed_models = excluded.listed_models, \
             updated_at = excluded.updated_at",
        )
        .bind(&entry.id)
        .bind(&entry.label)
        .bind(&entry.model)
        .bind(&entry.base_url)
        .bind(serde_json::to_string(&entry.reasoning_levels)?)
        .bind(&entry.default_reasoning)
        .bind(entry.multimodal)
        .bind(entry.video)
        .bind(i64::from(entry.max_tokens))
        .bind(entry.context_window.map(i64::from))
        .bind(is_default)
        .bind(entry.price.map(|p| p.input_usd_per_m))
        .bind(entry.price.map(|p| p.output_usd_per_m))
        .bind(position)
        .bind(
            entry
                .listed_models
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
        )
        .bind(created_at)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        self.get_model(&entry.id)
            .await?
            .ok_or_else(|| anyhow!("model {} vanished after saving", entry.id))
    }

    /// Remove a model. Returns whether it existed. If it was the default, the first remaining
    /// entry becomes the default.
    pub async fn delete_model(&self, id: &str) -> Result<bool> {
        let mut tx = self.pool.begin().await?;
        let removed = sqlx::query("DELETE FROM models WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?
            .rows_affected()
            > 0;
        let has_default: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM models WHERE is_default")
            .fetch_one(&mut *tx)
            .await?;
        if has_default == 0 {
            sqlx::query(
                "UPDATE models SET is_default = 1 WHERE id = \
                 (SELECT id FROM models ORDER BY position, id LIMIT 1)",
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(removed)
    }

    // -- server-wide settings ----------------------------------------------------------------

    /// The setting saved under `key`, if any.
    pub async fn setting(&self, key: &str) -> Result<Option<Value>> {
        let value: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
            .bind(key)
            .fetch_optional(&self.pool)
            .await?;
        value
            .map(|v| serde_json::from_str(&v))
            .transpose()
            .map_err(Into::into)
    }

    /// Save `value` under `key`, or remove the setting (back to the default) with `None`.
    pub async fn set_setting(&self, key: &str, value: Option<&Value>) -> Result<()> {
        match value {
            Some(v) => {
                sqlx::query(
                    "INSERT INTO settings (key, value) VALUES (?, ?) \
                     ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                )
                .bind(key)
                .bind(serde_json::to_string(v)?)
                .execute(&self.pool)
                .await?;
            }
            None => {
                sqlx::query("DELETE FROM settings WHERE key = ?")
                    .bind(key)
                    .execute(&self.pool)
                    .await?;
            }
        }
        Ok(())
    }

    /// Whether anything is saved under `name` in the secrets table (without decrypting it).
    pub async fn has_secret(&self, name: &str) -> Result<bool> {
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM secrets WHERE name = ?")
            .bind(name)
            .fetch_one(&self.pool)
            .await?;
        Ok(n > 0)
    }

    /// Remove a saved secret, whether or not it can be decrypted. Returns whether there was one.
    pub async fn delete_secret(&self, name: &str) -> Result<bool> {
        let res = sqlx::query("DELETE FROM secrets WHERE name = ?")
            .bind(name)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }
}

/// `seq` is computed inside the INSERT, so it is atomic with respect to other writers.
async fn insert_event(
    conn: &mut sqlx::SqliteConnection,
    run_id: Uuid,
    kind: &str,
    data: &Value,
) -> Result<i64> {
    let row = sqlx::query(
        "INSERT INTO events (run_id, seq, type, data, created_at) \
         SELECT ?1, COALESCE(MAX(seq), 0) + 1, ?2, ?3, ?4 FROM events WHERE run_id = ?1 RETURNING seq",
    )
    .bind(run_id.to_string())
    .bind(kind)
    .bind(serde_json::to_string(data)?)
    .bind(now_ms())
    .fetch_one(&mut *conn)
    .await?;
    Ok(row.try_get("seq")?)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Saving a model reads before it writes; another write in between must not fail it with
    /// "database is locked" (SQLITE_BUSY_SNAPSHOT, which `busy_timeout` doesn't wait out).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_model_is_saved_while_something_else_writes() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect(&format!("sqlite://{}/cedar.db", dir.path().display())).await.unwrap();
        let entry = ModelEntry {
            id: "m".into(),
            label: "m".into(),
            model: "m".into(),
            base_url: "http://localhost:8000/v1".into(),
            reasoning_levels: vec![],
            default_reasoning: None,
            multimodal: false,
            video: false,
            max_tokens: 1024,
            context_window: None,
            is_default: true,
            price: None,
            position: 0,
            listed_models: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        let writer = {
            let store = store.clone();
            tokio::spawn(async move {
                for i in 0..300 {
                    store.set_setting("other", Some(&json!(i))).await.unwrap();
                }
            })
        };
        for _ in 0..100 {
            store.upsert_model(&entry).await.unwrap();
        }
        writer.await.unwrap();
    }

    pub(crate) fn new_run(owner: &str) -> NewRun {
        NewRun {
            owner: owner.into(),
            prompt: "hi".into(),
            system: "sys".into(),
            model_id: "m".into(),
            model: "m".into(),
            reasoning: None,
            max_turns: 5,
            parent_id: None,
            tools: None,
            skills: vec![],
            attachments: vec![],
            callback_url: None,
            callback_secret: None,
            plan: PlanMode::Off,
            plan_confirm: PlanConfirm::Auto,
            interactive: false,
            hold_writes: false,
            guide: false,
            guide_display: None,
            operate: false,
            locale: "en".into(),
            timezone: None,
            import_attachments: false,
            model_auto: false,
            private: false,
        }
    }

    fn completed(text: &str) -> Finish<'_> {
        Finish {
            status: RunStatus::Completed,
            final_text: Some(text),
            stop_reason: Some("end_turn"),
            error: None,
            event_kind: event::RUN_COMPLETED,
            event_data: json!({ "final_text": text }),
        }
    }

    #[tokio::test]
    async fn runs_from_before_continuations_migrate_and_can_be_continued() {
        let opts = SqliteConnectOptions::from_str("sqlite::memory:")
            .unwrap()
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .unwrap();
        let mut first_only = sqlx::migrate!("./migrations");
        first_only.migrations = first_only.migrations[..1].to_vec().into();
        first_only.run(&pool).await.unwrap();
        let old = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO runs (id, owner, status, prompt, system, model, max_turns, created_at) \
             VALUES (?, 'a', 'completed', 'p', 's', 'm', 5, 1)",
        )
        .bind(old.to_string())
        .execute(&pool)
        .await
        .unwrap();

        let store = Store::migrated(pool).await.unwrap();
        let run = store.get_run(old).await.unwrap().unwrap();
        assert_eq!(
            (run.workspace_id, run.parent_id, run.workspace_reused),
            (old, None, false)
        );

        // Its workspace is long gone, so a continuation gets a new one.
        let child = store
            .insert_run(
                &NewRun {
                    parent_id: Some(old),
                    ..new_run("a")
                },
                5,
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(child.parent_id, Some(old));
        assert!(!child.workspace_reused);
        assert_eq!(child.workspace_id, child.id);
    }

    #[tokio::test]
    async fn active_run_limit_is_enforced_per_owner() {
        let store = Store::connect_memory().await.unwrap();
        let a = store
            .insert_run_limited(&new_run("a"), 2)
            .await
            .unwrap()
            .unwrap();
        store
            .insert_run_limited(&new_run("a"), 2)
            .await
            .unwrap()
            .unwrap();
        assert!(store
            .insert_run_limited(&new_run("a"), 2)
            .await
            .unwrap()
            .is_none());
        // Another owner is unaffected, and finishing a run frees a slot.
        assert!(store
            .insert_run_limited(&new_run("b"), 2)
            .await
            .unwrap()
            .is_some());
        store
            .finish_run(a.id, completed("done"))
            .await
            .unwrap()
            .unwrap();
        assert!(store
            .insert_run_limited(&new_run("a"), 2)
            .await
            .unwrap()
            .is_some());
        assert_eq!(store.count_active("a").await.unwrap(), 2);
    }

    #[tokio::test]
    async fn finish_is_idempotent_and_records_terminal_event() {
        let store = Store::connect_memory().await.unwrap();
        let run = store
            .insert_run_limited(&new_run("a"), 5)
            .await
            .unwrap()
            .unwrap();
        store.mark_running(run.id).await.unwrap();
        store
            .append_event(run.id, event::RUN_STARTED, &json!({}))
            .await
            .unwrap();

        let finished = store.finish_run(run.id, completed("ok")).await.unwrap().unwrap();
        assert_eq!((finished.seq, finished.callback), (2, false));
        assert_eq!(
            store.finish_run(run.id, completed("again")).await.unwrap(),
            None
        );
        // The notification is in the owner's stream, and nothing is queued for delivery.
        let notes = store.notifications_after("a", false, 0, 10).await.unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!((notes[0].id, notes[0].run_id, notes[0].seq), (finished.notification, run.id, 2));
        assert_eq!((notes[0].kind, notes[0].stop_reason.as_deref()), ("run.completed", Some("end_turn")));
        assert!(store.notifications_after("a", false, finished.notification, 10).await.unwrap().is_empty());
        assert!(store.notifications_after("b", false, 0, 10).await.unwrap().is_empty());
        assert!(store.due_deliveries(10).await.unwrap().is_empty());
        assert_eq!(store.next_delivery_at().await.unwrap(), None);

        let got = store.get_run(run.id).await.unwrap().unwrap();
        assert_eq!(got.status, RunStatus::Completed);
        assert_eq!(got.final_text.as_deref(), Some("ok"));
        let events = store.events_after(run.id, 0, 100).await.unwrap();
        assert_eq!(events.iter().map(|e| e.seq).collect::<Vec<_>>(), [1, 2]);
        assert!(events[1].is_terminal());
        assert_eq!(store.events_after(run.id, 1, 100).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_run_with_a_callback_queues_a_delivery_that_a_continuation_inherits() {
        let store = Store::connect_memory().await.unwrap();
        let new = NewRun {
            callback_url: Some("https://hooks.example/cedar".into()),
            callback_secret: Some("s3cret".into()),
            ..new_run("a")
        };
        let run = store.insert_run_limited(&new, 5).await.unwrap().unwrap();
        assert_eq!(run.callback_url.as_deref(), Some("https://hooks.example/cedar"));
        assert_eq!(store.delivery_status(run.id).await.unwrap(), None);

        let finished = store.finish_run(run.id, completed("ok")).await.unwrap().unwrap();
        assert!(finished.callback);
        let due = store.due_deliveries(10).await.unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].url, "https://hooks.example/cedar");
        assert_eq!(due[0].secret.as_deref(), Some("s3cret"));
        assert_eq!((due[0].attempts, due[0].notification.id), (0, finished.notification));
        assert!(store.next_delivery_at().await.unwrap().is_some());

        // A failed attempt is retried later; a delivered one is done.
        let later = Utc::now() + chrono::Duration::hours(1);
        store
            .record_delivery(finished.notification, Err(("503".into(), Some(later))))
            .await
            .unwrap();
        assert!(store.due_deliveries(10).await.unwrap().is_empty());
        assert_eq!(store.next_delivery_at().await.unwrap().unwrap().timestamp(), later.timestamp());
        let (attempts, delivered, error) = store.delivery_status(run.id).await.unwrap().unwrap();
        assert_eq!((attempts, delivered, error.as_deref()), (1, None, Some("503")));
        store.record_delivery(finished.notification, Ok(())).await.unwrap();
        assert_eq!(store.next_delivery_at().await.unwrap(), None);
        let (attempts, delivered, error) = store.delivery_status(run.id).await.unwrap().unwrap();
        assert!(attempts == 2 && delivered.is_some() && error.is_none());

        // The continuation keeps the webhook unless it names its own.
        let child = NewRun { parent_id: Some(run.id), ..new_run("a") };
        let child = store.insert_run(&child, 5).await.unwrap().unwrap();
        assert_eq!(child.callback_url.as_deref(), Some("https://hooks.example/cedar"));
        store.finish_run(child.id, completed("ok")).await.unwrap();
        let due = store.due_deliveries(10).await.unwrap();
        assert_eq!((due.len(), due[0].secret.as_deref()), (1, Some("s3cret")));
        assert_eq!(due[0].notification.parent_id, Some(run.id));
        let own = NewRun {
            parent_id: Some(child.id),
            callback_url: Some("https://other.example/".into()),
            ..new_run("a")
        };
        let own = store.insert_run(&own, 5).await.unwrap().unwrap();
        assert_eq!(own.callback_url.as_deref(), Some("https://other.example/"));

        // Deleting a run takes its notification with it.
        store.finish_run(own.id, completed("ok")).await.unwrap();
        assert!(store.delete_finished_run(own.id).await.unwrap());
        assert_eq!(store.delivery_status(own.id).await.unwrap(), None);
        assert_eq!(store.notifications_after("a", false, 0, 10).await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn orphans_are_failed_and_deleting_cascades() {
        let store = Store::connect_memory().await.unwrap();
        let queued = store
            .insert_run_limited(&new_run("a"), 5)
            .await
            .unwrap()
            .unwrap();
        let running = store
            .insert_run_limited(&new_run("a"), 5)
            .await
            .unwrap()
            .unwrap();
        store.mark_running(running.id).await.unwrap();
        store
            .append_message(running.id, "user", &json!("hi"))
            .await
            .unwrap();

        let mut failed = store.fail_orphans().await.unwrap();
        failed.sort();
        assert_eq!(failed.len(), 2);
        for id in [queued.id, running.id] {
            let run = store.get_run(id).await.unwrap().unwrap();
            assert_eq!(run.status, RunStatus::Failed);
            assert!(store.events_after(id, 0, 10).await.unwrap()[0].is_terminal());
        }

        assert!(store.delete_finished_run(running.id).await.unwrap());
        assert!(store.get_run(running.id).await.unwrap().is_none());
        assert!(store.list_messages(running.id).await.unwrap().is_empty());
        assert!(store
            .events_after(running.id, 0, 10)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn active_runs_cannot_be_deleted_and_listing_paginates_newest_first() {
        let store = Store::connect_memory().await.unwrap();
        let mut ids = Vec::new();
        for _ in 0..3 {
            ids.push(
                store
                    .insert_run_limited(&new_run("a"), 10)
                    .await
                    .unwrap()
                    .unwrap()
                    .id,
            );
        }
        assert!(!store.delete_finished_run(ids[0]).await.unwrap());

        let page1 = store.list_runs("a", None, None, 2).await.unwrap();
        assert_eq!(
            page1.iter().map(|r| r.id).collect::<Vec<_>>(),
            [ids[2], ids[1]]
        );
        let page2 = store
            .list_runs("a", None, Some(page1[1].id), 2)
            .await
            .unwrap();
        assert_eq!(page2.iter().map(|r| r.id).collect::<Vec<_>>(), [ids[0]]);
        assert!(store
            .list_runs("b", None, None, 10)
            .await
            .unwrap()
            .is_empty());
        assert_eq!(
            store
                .list_runs("a", Some(RunStatus::Failed), None, 10)
                .await
                .unwrap()
                .len(),
            0
        );
    }

    #[tokio::test]
    async fn messages_keep_order_and_content_verbatim() {
        let store = Store::connect_memory().await.unwrap();
        let run = store
            .insert_run_limited(&new_run("a"), 5)
            .await
            .unwrap()
            .unwrap();
        let blocks = json!([{ "type": "opaque", "content": [{ "payload": "abc==" }] }]);
        store
            .append_message(run.id, "user", &json!("hi"))
            .await
            .unwrap();
        store
            .append_message(run.id, "assistant", &blocks)
            .await
            .unwrap();
        let msgs = store.list_messages(run.id).await.unwrap();
        assert_eq!(msgs.iter().map(|m| m.seq).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(msgs[1].content, blocks);
    }

    #[tokio::test]
    async fn llm_calls_and_the_sent_prompt_are_kept_with_the_run() {
        let store = Store::connect_memory().await.unwrap();
        let run = store
            .insert_run_limited(&new_run("a"), 5)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(store.sent_prompt(run.id).await.unwrap(), (None, None));
        let tools = [json!({ "name": "bash" })];
        store
            .record_sent_prompt(run.id, "sys + note", &tools)
            .await
            .unwrap();
        assert_eq!(
            store.sent_prompt(run.id).await.unwrap(),
            (Some("sys + note".into()), Some(json!(tools)))
        );

        let call = |turn, error: Option<&str>| NewCall {
            turn,
            purpose: crate::trace::AGENT,
            request: json!({ "message_count": turn }),
            response: error
                .is_none()
                .then(|| json!({ "stop_reason": "end_turn" })),
            error: error.map(String::from),
            started_at: to_dt(1_000),
            duration_ms: 42,
        };
        assert_eq!(
            store.record_llm_call(run.id, &call(1, None)).await.unwrap(),
            1
        );
        assert_eq!(
            store
                .record_llm_call(run.id, &call(2, Some("boom")))
                .await
                .unwrap(),
            2
        );
        let calls = store.list_llm_calls(run.id).await.unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(
            calls[0].response,
            Some(json!({ "stop_reason": "end_turn" }))
        );
        assert_eq!(calls[0].duration_ms, 42);
        assert_eq!(calls[1].turn, 2);
        assert_eq!(calls[1].response, None);
        assert_eq!(calls[1].error.as_deref(), Some("boom"));
    }

    #[tokio::test]
    async fn attachments_are_stored_with_the_run_and_deleted_with_it() {
        let store = Store::connect_memory().await.unwrap();
        let files = vec![
            Attachment {
                name: "a.png".into(),
                media_type: "image/png".into(),
                data: "aGk=".into(),
            },
            Attachment {
                name: "b.pdf".into(),
                media_type: "application/pdf".into(),
                data: "cGRm".into(),
            },
        ];
        let new = NewRun {
            attachments: files.clone(),
            plan: PlanMode::Off,
            plan_confirm: PlanConfirm::Auto,
            interactive: false,
            hold_writes: false,
            guide: false,
            guide_display: None,
            operate: false,
            locale: "en".into(),
            timezone: None,
            import_attachments: false,
            model_auto: false,
            private: false,
            ..new_run("a")
        };
        let run = store.insert_run_limited(&new, 5).await.unwrap().unwrap();
        assert_eq!(store.list_attachments(run.id).await.unwrap(), files);

        // A continuation copies the parent's messages, not its attachment rows.
        store.finish_run(run.id, completed("done")).await.unwrap();
        let child = NewRun {
            parent_id: Some(run.id),
            ..new_run("a")
        };
        let child = store.insert_run(&child, 5).await.unwrap().unwrap();
        assert!(store.list_attachments(child.id).await.unwrap().is_empty());

        store.finish_run(child.id, completed("done")).await.unwrap();
        assert!(store.delete_finished_run(child.id).await.unwrap());
        assert!(store.delete_finished_run(run.id).await.unwrap());
        assert!(store.list_attachments(run.id).await.unwrap().is_empty());
    }
}
