//! Owns the lifecycle of runs inside this process: queueing, cancellation, timeouts, and making
//! sure every run ends in exactly one terminal state with its browser destroyed and its sandbox
//! destroyed or kept.
//!
//! A run that completes keeps its sandbox for the next run in its workspace (the conversation's
//! next turn), so what it left running and installed is still there. Once the conversation has
//! been idle for the `sandbox_idle_minutes` setting (an admin sets it with
//! `PUT /v1/admin/settings`), the sandbox is paused (an OpenShell one is stopped, keeping its
//! files); the next run resumes it. It is destroyed with its workspace, when the server stops, or when a run that
//! used it doesn't complete.

use crate::agent::{note_memory, run_agent, AgentEnv, AgentError, Completion};
use crate::browser::{BrowserFactory, BrowserSession};
use crate::computer::{ComputerSession, Computers};
use crate::events::{Emitter, EventHub};
use crate::models::{event, Run, RunStatus};
use crate::sandbox::{self, Runtime, Sandbox, SandboxFactory};
use crate::store::{Finish, Store};
use anyhow::Result;
use futures_util::future::join_all;
use serde_json::json;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use uuid::Uuid;

/// Where a run's sandbox is parked once created, so cleanup doesn't depend on the run task finishing.
type SandboxSlot = Arc<Mutex<Option<Arc<dyn Sandbox>>>>;

/// How long a conversation's sandbox keeps running after a turn when no admin has said.
pub const DEFAULT_IDLE_MINUTES: u32 = 10;
/// The most `sandbox_idle_minutes` accepts: a day.
pub const MAX_IDLE_MINUTES: u32 = 24 * 60;
/// Where the setting is saved in the settings table.
const IDLE_SETTING: &str = "sandbox_idle_minutes";

/// The saved `sandbox_idle_minutes`, or `None` when it is the default.
pub async fn saved_idle_minutes(store: &Store) -> Result<Option<u32>> {
    let value = store.setting(IDLE_SETTING).await?;
    Ok(value
        .and_then(|v| v.as_u64())
        .and_then(|n| u32::try_from(n).ok()))
}

/// How long, in minutes, a sandbox is kept running after its run before it is paused.
pub async fn idle_minutes(store: &Store) -> Result<u32> {
    Ok(saved_idle_minutes(store)
        .await?
        .unwrap_or(DEFAULT_IDLE_MINUTES))
}

/// Whether `minutes` is in the range `sandbox_idle_minutes` accepts; the error says what is.
pub fn check_idle_minutes(minutes: u32) -> Result<(), String> {
    if minutes <= MAX_IDLE_MINUTES {
        Ok(())
    } else {
        Err(format!(
            "sandbox_idle_minutes must be between 0 and {MAX_IDLE_MINUTES}"
        ))
    }
}

/// Save `sandbox_idle_minutes` (see [`check_idle_minutes`]), or go back to the default with
/// `None`. It applies from the next run that ends.
pub async fn set_idle_minutes(store: &Store, minutes: Option<u32>) -> Result<()> {
    store
        .set_setting(IDLE_SETTING, minutes.map(|n| json!(n)).as_ref())
        .await
}

/// The least `run_timeout_secs` accepts: a minute.
pub const MIN_RUN_TIMEOUT_SECS: u64 = 60;
/// The most `run_timeout_secs` accepts: a day.
pub const MAX_RUN_TIMEOUT_SECS: u64 = 24 * 60 * 60;
/// Where the run time limit is saved in the settings table. Unset: `RUN_TIMEOUT_SECS`.
const RUN_TIMEOUT_SETTING: &str = "run_timeout_secs";

/// The saved `run_timeout_secs`, or `None` when it is the default (`RUN_TIMEOUT_SECS`).
pub async fn saved_run_timeout_secs(store: &Store) -> Result<Option<u64>> {
    Ok(store
        .setting(RUN_TIMEOUT_SETTING)
        .await?
        .and_then(|v| v.as_u64()))
}

/// Whether `secs` is in the range `run_timeout_secs` accepts; the error says what is.
pub fn check_run_timeout_secs(secs: u64) -> Result<(), String> {
    if (MIN_RUN_TIMEOUT_SECS..=MAX_RUN_TIMEOUT_SECS).contains(&secs) {
        Ok(())
    } else {
        Err(format!(
            "run_timeout_secs must be between {MIN_RUN_TIMEOUT_SECS} and {MAX_RUN_TIMEOUT_SECS}"
        ))
    }
}

/// A run's time limit: the saved `run_timeout_secs`, else `default` (`RUN_TIMEOUT_SECS`). Read as
/// the run starts, by the manager that enforces it and by the agent that tells the model how much
/// is left (see [`crate::agent::time_note`]).
pub async fn run_time_limit(store: &Store, default: Duration) -> Duration {
    match saved_run_timeout_secs(store).await {
        Ok(secs) => secs.map_or(default, Duration::from_secs),
        Err(e) => {
            tracing::warn!(error = %format!("{e:#}"), "could not read run_timeout_secs; using RUN_TIMEOUT_SECS");
            default
        }
    }
}

/// Save `run_timeout_secs` (see [`check_run_timeout_secs`]), or go back to `RUN_TIMEOUT_SECS`
/// with `None`. It applies from the next run that starts.
pub async fn set_run_timeout_secs(store: &Store, secs: Option<u64>) -> Result<()> {
    store
        .set_setting(RUN_TIMEOUT_SETTING, secs.map(|n| json!(n)).as_ref())
        .await
}

/// A completed run's sandbox, kept for the next run in its workspace.
struct Parked {
    sandbox: Arc<dyn Sandbox>,
    /// Cancels the pending pause.
    stop: CancellationToken,
    /// Pauses the sandbox once the idle time is up.
    pausing: tokio::task::JoinHandle<()>,
}

impl Parked {
    /// Cancel the pending pause, or wait for one already under way, and hand the sandbox back.
    async fn take(self) -> Arc<dyn Sandbox> {
        self.stop.cancel();
        let _ = self.pausing.await;
        self.sandbox
    }
}

#[derive(Clone)]
pub struct RunManager(Arc<Inner>);

struct Inner {
    store: Store,
    hub: Arc<EventHub>,
    env: AgentEnv,
    sandboxes: Arc<dyn SandboxFactory>,
    /// `None` when the browser is turned off.
    browsers: Option<Arc<dyn BrowserFactory>>,
    /// `None` when the computer is turned off.
    computers: Option<Arc<Computers>>,
    /// Bounds how many runs execute at once; the rest stay `queued`.
    slots: Arc<Semaphore>,
    /// `RUN_TIMEOUT_SECS`: the time limit when no admin has saved `run_timeout_secs`.
    run_timeout: Duration,
    /// Cancellation handles for runs that are queued or running in this process.
    active: Mutex<HashMap<Uuid, CancellationToken>>,
    tracker: TaskTracker,
    shutting_down: AtomicBool,
    /// Stops background housekeeping on shutdown.
    stop: CancellationToken,
    /// Sandboxes kept for their workspace's next run, by workspace.
    parked: Mutex<HashMap<Uuid, Parked>>,
    /// Owners whose memory is being consolidated right now (see [`RunManager::consolidate_memory`]).
    consolidating: Mutex<std::collections::HashSet<String>>,
    /// Per owner, the turn to note what a run learned (see [`Inner::note`]). Entries are dropped
    /// once nobody holds or waits for them.
    noting: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Completed runs whose notes are not in yet (see [`RunManager::is_noting`]).
    noting_runs: Mutex<std::collections::HashSet<Uuid>>,
}

impl RunManager {
    /// Consolidate the memory of owners who have had runs since their last pass and have been
    /// idle for an hour (see [`crate::memory::consolidate`]).
    pub async fn consolidate_idle_owners(&self) {
        let Some(memories) = &self.0.env.memories else { return };
        if self.0.env.memory_consolidate_after == 0 {
            return;
        }
        let idle_before = chrono::Utc::now() - chrono::Duration::hours(1);
        let owners = match memories.owners_idle_since(idle_before).await {
            Ok(o) => o,
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), "could not list owners for memory consolidation");
                return;
            }
        };
        for owner in owners {
            self.0.clone().consolidate_memory(owner, None);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        store: Store,
        hub: Arc<EventHub>,
        env: AgentEnv,
        sandboxes: Arc<dyn SandboxFactory>,
        browsers: Option<Arc<dyn BrowserFactory>>,
        computers: Option<Arc<Computers>>,
        max_concurrent_runs: usize,
        run_timeout: Duration,
    ) -> Self {
        Self(Arc::new(Inner {
            store,
            hub,
            env,
            sandboxes,
            browsers,
            computers,
            slots: Arc::new(Semaphore::new(max_concurrent_runs)),
            run_timeout,
            active: Mutex::new(HashMap::new()),
            tracker: TaskTracker::new(),
            shutting_down: AtomicBool::new(false),
            stop: CancellationToken::new(),
            parked: Mutex::new(HashMap::new()),
            consolidating: Mutex::new(Default::default()),
            noting: Mutex::new(HashMap::new()),
            noting_runs: Mutex::new(Default::default()),
        }))
    }

    /// Fail runs a previous process left unfinished and remove their sandboxes.
    /// Call once at startup, before accepting requests.
    pub async fn recover(&self) -> Result<()> {
        let failed = self.0.store.fail_orphans().await?;
        let interrupted = self.0.store.fail_interrupted_held().await?;
        if interrupted > 0 {
            tracing::warn!(
                count = interrupted,
                "held calls were being sent when the previous process stopped; marked failed for their owners to check"
            );
        }
        if !failed.is_empty() {
            tracing::warn!(
                count = failed.len(),
                "marked runs left over from a previous process as failed"
            );
        }
        match self.0.sandboxes.cleanup_orphans().await {
            Ok(0) => {}
            Ok(n) => tracing::warn!(
                count = n,
                "removed sandboxes left over from a previous process"
            ),
            // Docker or the OpenShell gateway may simply be down right now; /readyz reports that.
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), "could not clean up leftover sandboxes")
            }
        }
        // Encryption was turned on since: the workspaces still on disk are sealed.
        match self.0.sandboxes.prepare_workspaces().await {
            Ok(0) => {}
            Ok(n) => tracing::info!(count = n, "sealed workspaces that were on disk"),
            Err(e) => tracing::warn!(error = %format!("{e:#}"), "could not seal the workspaces on disk; they are sealed when next used"),
        }
        if let Some(browsers) = &self.0.browsers {
            match browsers.cleanup_orphans().await {
                Ok(0) => {}
                Ok(n) => tracing::warn!(
                    count = n,
                    "removed browser containers left over from a previous process"
                ),
                Err(e) => {
                    tracing::warn!(error = %format!("{e:#}"), "could not clean up leftover browsers")
                }
            }
        }
        if let Some(computers) = &self.0.computers {
            match computers.cleanup_orphans().await {
                Ok(0) => {}
                Ok(n) => tracing::warn!(
                    count = n,
                    "removed computer containers left over from a previous process"
                ),
                Err(e) => {
                    tracing::warn!(error = %format!("{e:#}"), "could not clean up leftover computers")
                }
            }
        }
        if let Err(e) = self.remove_stray_workspaces().await {
            tracing::warn!(error = %format!("{e:#}"), "could not clean up leftover workspaces");
        }
        Ok(())
    }

    /// Remove this cedar's workspace volumes that the database no longer considers live (expired or
    /// deleted while docker was unreachable, or from a database that was reset). Another cedar's
    /// on the same Docker stay (see [`crate::instance`]).
    async fn remove_stray_workspaces(&self) -> Result<()> {
        let live: std::collections::HashSet<Uuid> =
            self.0.store.live_workspaces().await?.into_iter().collect();
        for ws in self.0.sandboxes.list_workspaces().await? {
            if !live.contains(&ws) {
                self.remove_workspace(ws).await;
            }
        }
        Ok(())
    }

    /// Delete a workspace's files, and the sandbox kept for it. Failures are logged; startup
    /// recovery retries them.
    pub async fn remove_workspace(&self, workspace_id: Uuid) {
        // A container that still mounts the volume would keep it from being removed.
        if let Some(sandbox) = self.0.unpark(workspace_id).await {
            sandbox.destroy().await;
        }
        if let Err(e) = self.0.sandboxes.remove_workspace(workspace_id).await {
            tracing::warn!(%workspace_id, error = %format!("{e:#}"), "could not remove workspace");
        }
    }

    /// Periodically remove workspaces that have been idle for longer than `ttl`.
    pub fn start_janitor(&self, ttl: Duration) {
        let manager = self.clone();
        let every = ttl.min(Duration::from_secs(300));
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = manager.0.stop.cancelled() => return,
                    _ = tokio::time::sleep(every) => {}
                }
                if let Err(e) = manager.expire_workspaces(ttl).await {
                    tracing::warn!(error = %format!("{e:#}"), "workspace cleanup failed");
                }
                manager.consolidate_idle_owners().await;
            }
        });
    }

    /// Expire and remove workspaces idle for longer than `ttl`. Returns how many were removed.
    pub async fn expire_workspaces(&self, ttl: Duration) -> Result<usize> {
        let cutoff = chrono::Utc::now() - chrono::Duration::from_std(ttl)?;
        let expired = self.0.store.expire_idle_workspaces(cutoff).await?;
        for &ws in &expired {
            self.remove_workspace(ws).await;
        }
        if !expired.is_empty() {
            tracing::info!(count = expired.len(), "removed idle workspaces");
        }
        Ok(expired.len())
    }

    /// Start executing a freshly inserted (`queued`) run in the background.
    pub fn spawn(&self, run: Run) {
        let token = CancellationToken::new();
        self.0.hub.register(run.id);
        self.0.active.lock().unwrap().insert(run.id, token.clone());
        let inner = self.0.clone();
        self.0
            .tracker
            .spawn(async move { inner.execute(run, token).await });
    }

    /// Hand a client's answer to what a run is waiting for (`plan`, or `approval:<id>`). False if
    /// it isn't waiting for that.
    pub fn answer(&self, id: Uuid, key: &str, value: serde_json::Value) -> bool {
        self.0.env.waits.answer(id, key, value)
    }

    /// Ask a queued/running run to stop. Returns false if it isn't active in this process.
    /// Cancellation is asynchronous: the run reaches `cancelled` shortly after.
    pub fn cancel(&self, id: Uuid) -> bool {
        match self.0.active.lock().unwrap().get(&id) {
            Some(token) => {
                token.cancel();
                true
            }
            None => false,
        }
    }

    /// Whether what the completed run `id` learned is still being noted.
    pub fn is_noting(&self, id: Uuid) -> bool {
        self.0.noting_runs.lock().unwrap().contains(&id)
    }

    /// Cancelled when the server begins to shut down ([`Self::begin_shutdown`]).
    pub fn stopping(&self) -> CancellationToken {
        self.0.stop.clone()
    }

    /// First phase of shutdown: cancel every active run so streams and tasks wind down.
    pub fn begin_shutdown(&self) {
        self.0.shutting_down.store(true, Ordering::SeqCst);
        self.0.stop.cancel();
        for token in self.0.active.lock().unwrap().values() {
            token.cancel();
        }
    }

    /// Second phase: wait (up to `grace`) for run tasks to finish recording their final state,
    /// then destroy the sandboxes kept for idle conversations.
    pub async fn drain(&self, grace: Duration) {
        self.0.tracker.close();
        if tokio::time::timeout(grace, self.0.tracker.wait())
            .await
            .is_err()
        {
            tracing::warn!("runs were still finishing after the shutdown grace period");
        }
        let parked = std::mem::take(&mut *self.0.parked.lock().unwrap());
        let sandboxes = &self.0.sandboxes;
        join_all(parked.into_iter().map(|(workspace_id, p)| async move {
            let sandbox = p.take().await;
            // What a kept sandbox changed since its run ended (a server it left running).
            if let Err(e) = sandboxes.seal_workspace(workspace_id).await {
                tracing::error!(%workspace_id, error = %format!("{e:#}"), "could not seal the workspace; its last seal stands");
            }
            sandbox.destroy().await
        }))
        .await;
    }
}

impl Inner {
    async fn execute(self: Arc<Self>, run: Run, token: CancellationToken) {
        // The work runs in a child task so a panic still ends in a recorded failure and a
        // destroyed sandbox, instead of a run stuck `running` with streams that never close.
        let sandbox = SandboxSlot::default();
        // Nothing starts until the model first uses the browser.
        let browser = self
            .browsers
            .as_ref()
            .map(|factory| Arc::new(BrowserSession::new(factory.clone(), run.id)));
        // Nor until it first uses the computer: a desktop in a container on the conversation's
        // files, or the user's own, whichever is in force as the run starts.
        let computer: Option<Arc<ComputerSession>> = match &self.computers {
            Some(computers) => Some(Arc::new(computers.session(run.id, run.workspace_id, run.interactive, crate::computer::OnScreen::of(&run)).await)),
            None => None,
        };
        let child = {
            let (inner, run, token, slot, browser, computer) = (
                self.clone(),
                run.clone(),
                token.clone(),
                sandbox.clone(),
                browser.clone(),
                computer.clone(),
            );
            // What the run sends to outside APIs is recorded as its owner's.
            let scope = crate::egress::scope_for(&inner.env.egress, &run.owner).map(|s| s.run(run.id.to_string()));
            tokio::spawn(cedar_egress::scope_opt(scope, async move { inner.drive(&run, &token, &slot, browser, computer).await }))
        };
        let outcome = match child.await {
            Ok(outcome) => outcome,
            Err(e) => {
                tracing::error!(run_id = %run.id, error = ?e, "run task panicked");
                Err(AgentError::Failed("internal error".into()))
            }
        };
        let leftover = sandbox.lock().unwrap().take();
        if let Some(sandbox) = leftover {
            // With encryption on, the files are sealed while the sandbox still holds them,
            // whichever way the run ended (see `sandbox::seal`).
            if let Err(e) = self.sandboxes.seal_workspace(run.workspace_id).await {
                tracing::error!(run_id = %run.id, workspace_id = %run.workspace_id, error = %format!("{e:#}"), "could not seal the workspace; its last seal stands");
            }
            // Kept before the run is finalized, so a continuation (which can only be created
            // once it is) finds it. Shutdown destroys whatever is kept once runs have drained.
            if outcome.is_ok() && !self.shutting_down.load(Ordering::SeqCst) {
                self.park(run.workspace_id, sandbox).await;
            } else {
                sandbox.destroy().await;
            }
        }
        if let Some(browser) = browser {
            browser.destroy().await;
        }
        if let Some(computer) = computer {
            computer.destroy().await;
        }
        self.finalize(&run, outcome).await;
    }

    async fn drive(
        &self,
        run: &Run,
        token: &CancellationToken,
        slot: &SandboxSlot,
        browser: Option<Arc<BrowserSession>>,
        computer: Option<Arc<ComputerSession>>,
    ) -> Result<Completion, AgentError> {
        let _slot = tokio::select! {
            biased;
            _ = token.cancelled() => return Err(AgentError::Cancelled),
            slot = self.slots.clone().acquire_owned() => slot.map_err(|e| AgentError::Failed(e.to_string()))?,
        };

        let events = Emitter::new(self.store.clone(), self.hub.clone(), run.id);
        self.store.mark_running(run.id).await?;
        // Read once, so `run.started` names the runtime the sandbox is then started (or kept) on.
        let runtime = self.sandboxes.runtime().await;
        events
            .emit(
                event::RUN_STARTED,
                json!({
                    "model": run.model,
                    "model_id": run.model_id,
                    "reasoning": run.reasoning,
                    "max_turns": run.max_turns,
                    "parent_id": run.parent_id,
                    "workspace_id": run.workspace_id,
                    "workspace_reused": run.workspace_reused,
                    "sandbox": sandbox::describe(runtime, &self.env.sandbox),
                    "plan": run.plan,
                    "interactive": run.interactive,
                    "hold_writes": run.hold_writes,
                    "private": run.private,
                    "guide": run.guide,
                    "guide_display": run.guide_display,
                    "operate": run.operate,
                }),
            )
            .await?;

        // Parked in `slot` so `execute` can destroy it whichever way this function ends.
        let sandbox = match self.resume(run, runtime).await {
            Some(sandbox) => Ok(sandbox),
            None => self.sandboxes.create(run.id, run.workspace_id).await,
        };
        let sandbox = match sandbox {
            Ok(sandbox) => sandbox,
            Err(e) => {
                // The detail (daemon socket paths, image names, ...) is for operators, not API clients.
                tracing::error!(run_id = %run.id, error = %format!("{e:#}"), "could not create sandbox");
                return Err(AgentError::Failed(
                    "could not start the sandbox for this run".into(),
                ));
            }
        };
        *slot.lock().unwrap() = Some(sandbox.clone());

        // The time limit doesn't count time spent waiting for the client (the plan, approvals):
        // each time it is reached, it moves out by however long the run has waited so far.
        // The `run_timeout_secs` setting as the run starts; a change applies from the next run.
        let limit = run_time_limit(&self.store, self.run_timeout).await;
        let started = tokio::time::Instant::now();
        let agent = run_agent(&self.env, run, sandbox, browser, computer, &events, token);
        tokio::pin!(agent);
        loop {
            let deadline = started + limit + self.env.waits.paused(run.id);
            tokio::select! {
                result = &mut agent => return result,
                _ = tokio::time::sleep_until(deadline) => {
                    let moved = started + limit + self.env.waits.paused(run.id);
                    if moved <= tokio::time::Instant::now() {
                        return Err(AgentError::Failed(format!(
                            "run exceeded the {}s time limit",
                            limit.as_secs()
                        )));
                    }
                }
            }
        }
    }

    /// Keep a completed run's sandbox for the next run in `workspace_id`, and pause it once that
    /// hasn't come for the `sandbox_idle_minutes` setting.
    async fn park(&self, workspace_id: Uuid, sandbox: Arc<dyn Sandbox>) {
        let minutes = idle_minutes(&self.store).await.unwrap_or_else(|e| {
            tracing::warn!(error = %format!("{e:#}"), "could not read sandbox_idle_minutes; using the default");
            DEFAULT_IDLE_MINUTES
        });
        let idle = Duration::from_secs(u64::from(minutes) * 60);
        let stop = CancellationToken::new();
        let pausing = {
            let (sandbox, stop) = (sandbox.clone(), stop.clone());
            tokio::spawn(async move {
                tokio::select! {
                    _ = stop.cancelled() => {}
                    _ = tokio::time::sleep(idle) => {
                        sandbox.pause().await;
                        tracing::info!(%workspace_id, "paused an idle sandbox");
                    }
                }
            })
        };
        let parked = Parked {
            sandbox,
            stop,
            pausing,
        };
        // A workspace has one run at a time, so there is no other; but never leak one.
        let replaced = self.parked.lock().unwrap().insert(workspace_id, parked);
        if let Some(old) = replaced {
            old.take().await.destroy().await;
        }
    }

    /// Take back the sandbox kept for `workspace_id`, if there is one.
    async fn unpark(&self, workspace_id: Uuid) -> Option<Arc<dyn Sandbox>> {
        let parked = self.parked.lock().unwrap().remove(&workspace_id)?;
        Some(parked.take().await)
    }

    /// The sandbox kept for the run's workspace, resumed; `None` if there is none, it can't be
    /// resumed, or it runs on another runtime than `runtime` (an admin switched since), so a new
    /// one is started on the same workspace.
    async fn resume(&self, run: &Run, runtime: Runtime) -> Option<Arc<dyn Sandbox>> {
        let sandbox = self.unpark(run.workspace_id).await?;
        if sandbox.runtime() != runtime {
            tracing::info!(run_id = %run.id, from = sandbox.runtime().as_str(), to = runtime.as_str(), "the sandbox runtime changed; replacing the kept sandbox");
            // Gone before the new one starts, so the workspace volume is free to mount.
            sandbox.destroy().await;
            return None;
        }
        match sandbox.resume().await {
            Ok(()) => Some(sandbox),
            Err(e) => {
                tracing::warn!(run_id = %run.id, error = %format!("{e:#}"), "could not resume the kept sandbox; starting a new one");
                sandbox.destroy().await;
                None
            }
        }
    }

    /// Count the run for its owner's memory, note an episode for a run that failed or was
    /// cancelled (a completed one noted its own, see [`crate::agent`]), and start the
    /// consolidation pass when enough runs have finished.
    async fn memory_bookkeeping(self: &Arc<Self>, run: &Run) {
        let Some(memories) = &self.env.memories else { return };
        // A private run leaves nothing in memory, not even that it happened.
        if run.private {
            return;
        }
        if run.tools.as_ref().is_some_and(|t| !t.iter().any(|g| g == "memory" || g == crate::tools::REMEMBER)) {
            return;
        }
        if let Ok(Some(done)) = self.store.get_run(run.id).await {
            if done.status != RunStatus::Completed && self.env.memory_experience {
                let outcome = match done.status {
                    RunStatus::Failed => format!("failed: {}", done.error.as_deref().unwrap_or("unknown error")),
                    _ => "cancelled".to_string(),
                };
                let messages: Vec<serde_json::Value> = self
                    .store
                    .list_messages(run.id)
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .map(|m| json!({ "role": m.role, "content": m.content }))
                    .collect();
                let transcript = crate::memory::extract::transcript(&messages, &run.prompt);
                let row = crate::memory::extract::episode(run.id, &run.prompt, None, &outcome, &transcript, &[]);
                if let Err(e) = memories.remember(&run.owner, row, crate::memory::Actor::Run(run.id)).await {
                    tracing::warn!(run_id = %run.id, error = %format!("{e:#}"), "could not note the run as an episode");
                }
            }
        }
        if self.env.memory_consolidate_after == 0 {
            return;
        }
        match memories.run_finished(&run.owner).await {
            Ok(pending) if pending >= self.env.memory_consolidate_after => {
                self.clone().consolidate_memory(run.owner.clone(), Some(run.model_id.clone()));
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(run_id = %run.id, error = %format!("{e:#}"), "could not count the run for memory consolidation"),
        }
    }

    /// Run the consolidation pass for `owner` in the background, once at a time per owner, with
    /// `model_id` (or the default model).
    fn consolidate_memory(self: Arc<Self>, owner: String, model_id: Option<String>) {
        if !self.consolidating.lock().unwrap().insert(owner.clone()) {
            return;
        }
        let inner = self.clone();
        self.tracker.spawn(async move {
            let Some(memories) = &inner.env.memories else { return };
            let entry = model_id
                .and_then(|id| inner.env.integrations.models().iter().find(|m| m.id == id).cloned())
                .or_else(|| inner.env.integrations.default_entry());
            let (client, spec) = match entry {
                Some(entry) => (
                    inner.env.llm.client_for(&entry.id),
                    crate::memory::consolidate::ModelSpec {
                        model: entry.model.clone(),
                        max_tokens: entry.max_tokens,
                        reasoning: entry.default_reasoning.clone(),
                    },
                ),
                None => (None, crate::memory::consolidate::ModelSpec { model: String::new(), max_tokens: 1024, reasoning: None }),
            };
            match crate::memory::consolidate::run(memories, client.as_deref(), &spec, &owner).await {
                Ok(report) => tracing::info!(owner, ?report, "memory consolidated"),
                Err(e) => tracing::warn!(owner, error = %format!("{e:#}"), "memory consolidation failed"),
            }
            inner.consolidating.lock().unwrap().remove(&owner);
        });
    }

    /// Record the terminal state exactly once and release the run's in-memory bookkeeping, then
    /// see to what the run leaves in memory.
    async fn finalize(self: &Arc<Self>, run: &Run, outcome: Result<Completion, AgentError>) {
        let finish = match &outcome {
            Ok(done) => Finish {
                status: RunStatus::Completed,
                final_text: Some(&done.final_text),
                stop_reason: done.stop_reason.as_deref(),
                error: None,
                event_kind: event::RUN_COMPLETED,
                event_data: json!({ "final_text": done.final_text, "stop_reason": done.stop_reason }),
            },
            Err(AgentError::Cancelled) => Finish {
                status: RunStatus::Cancelled,
                final_text: None,
                stop_reason: None,
                error: None,
                event_kind: event::RUN_CANCELLED,
                event_data: json!({
                    "reason": if self.shutting_down.load(Ordering::SeqCst) { "server shutting down" } else { "cancelled by client" }
                }),
            },
            Err(AgentError::Failed(message)) => Finish {
                status: RunStatus::Failed,
                final_text: None,
                stop_reason: None,
                error: Some(message),
                event_kind: event::RUN_FAILED,
                event_data: json!({ "error": message }),
            },
        };

        // Said before the run shows as completed, so nobody sees it completed without.
        if outcome.as_ref().is_ok_and(|done| done.learned.is_some()) {
            self.noting_runs.lock().unwrap().insert(run.id);
        }
        match self.store.finish_run(run.id, finish).await {
            Ok(Some(done)) => {
                self.hub.notify(run.id, done.seq);
                // The owner's event stream, and the webhook worker if the run has a callback.
                self.hub.finished(&run.owner, done.notification, done.callback);
            }
            Ok(None) => {}
            // The run stays `running` in the database until the next startup recovery fails it.
            Err(e) => {
                tracing::error!(run_id = %run.id, error = ?e, "could not record the run's final state")
            }
        }
        // Dropping the hub entry wakes any stream one last time so it can drain and close.
        self.hub.remove(run.id);
        self.env.waits.forget(run.id);
        self.active.lock().unwrap().remove(&run.id);
        tracing::info!(run_id = %run.id, "run finished");
        // The run is over for everyone who follows it; what it leaves in memory comes after.
        if let Ok(done) = &outcome {
            self.note(run, done).await;
            self.noting_runs.lock().unwrap().remove(&run.id);
        }
        self.memory_bookkeeping(run).await;
    }

    /// Note what a completed run learned (see [`note_memory`]), one run of an owner at a time and
    /// in the order they ended, so an earlier run's facts never supersede a later one's. Shutdown
    /// skips it, and a failure is only logged: the run has already completed.
    async fn note(&self, run: &Run, done: &Completion) {
        if done.learned.is_none() {
            return;
        }
        let turn = self.noting.lock().unwrap().entry(run.owner.clone()).or_default().clone();
        {
            let _turn = turn.lock().await;
            let events = Emitter::new(self.store.clone(), self.hub.clone(), run.id);
            // The model call is recorded as its owner's, as the run's own were.
            let scope = crate::egress::scope_for(&self.env.egress, &run.owner).map(|s| s.run(run.id.to_string()));
            let noting = cedar_egress::scope_opt(scope, note_memory(&self.env, done, &events, &self.stop));
            match tokio::time::timeout(self.run_timeout, noting).await {
                Ok(Ok(()) | Err(AgentError::Cancelled)) => {}
                Ok(Err(AgentError::Failed(e))) => tracing::warn!(run_id = %run.id, error = %e, "could not note what the run learned"),
                Err(_) => tracing::warn!(run_id = %run.id, "noting what the run learned took too long"),
            }
        }
        let mut noting = self.noting.lock().unwrap();
        // This one and the map's: nobody else is waiting for it.
        if Arc::strong_count(&turn) == 2 {
            noting.remove(&run.owner);
        }
    }
}
