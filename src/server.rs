//! Running cedar's HTTP server, with room for a downstream build to extend it.
//!
//! `src/main.rs` calls [`serve`] with no [`Extensions`]. A separate crate that depends on cedar
//! (an enterprise edition, an in-house fork) can ship its own binary that calls it with some:
//!
//! ```no_run
//! use axum::routing::get;
//! use cedar::server::{serve, Extensions};
//!
//! # async fn run() -> anyhow::Result<()> {
//! let cfg = cedar::config::Config::from_env()?;
//! let ext = Extensions::default()
//!     .v1_routes(axum::Router::new().route("/audit", get(|| async { "[]" })))
//!     .on_start(|state| async move {
//!         // e.g. state.store.run_extension_migrations(sqlx::migrate!("./migrations")).await
//!         let _ = state;
//!         Ok(())
//!     });
//! serve(cfg, ext).await
//! # }
//! ```

use crate::api::{self, AppState};
use crate::config::Config;
use crate::instance::Instance;
use crate::llm::LlmRouter;
use crate::sandbox::Sandboxes;
use crate::store::Store;
use anyhow::{Context, Result};
use axum::Router;
use futures_util::future::BoxFuture;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

const SHUTDOWN_GRACE: Duration = Duration::from_secs(10);

/// Runs once at startup with the wired-up state; an error stops the server from starting.
pub type StartHook = Box<dyn FnOnce(AppState) -> BoxFuture<'static, Result<()>> + Send>;
/// Wraps the finished router, e.g. in a `tower` middleware.
pub type RouterLayer = Box<dyn FnOnce(Router) -> Router + Send>;

/// What a downstream build adds to cedar's server. The default adds nothing.
#[derive(Default)]
pub struct Extensions {
    /// Nested under `/v1`, behind the same authentication as cedar's own routes.
    pub v1_routes: Router<AppState>,
    /// Mounted at the top level without authentication.
    pub public_routes: Router<AppState>,
    /// Run in order after the model registry is loaded, before interrupted runs are recovered
    /// and before the server listens. Apply migrations here
    /// ([`Store::run_extension_migrations`]) and spawn background tasks (they must not block).
    pub on_start: Vec<StartHook>,
    /// Applied in order to the finished router, so the last one is outermost.
    pub layers: Vec<RouterLayer>,
}

impl Extensions {
    /// Add routes under `/v1` (authenticated). May be called more than once.
    pub fn v1_routes(mut self, routes: Router<AppState>) -> Self {
        self.v1_routes = self.v1_routes.merge(routes);
        self
    }

    /// Add top-level routes (not authenticated). May be called more than once.
    pub fn public_routes(mut self, routes: Router<AppState>) -> Self {
        self.public_routes = self.public_routes.merge(routes);
        self
    }

    /// Add a startup hook (see [`Self::on_start`](Extensions#structfield.on_start)).
    pub fn on_start<F, Fut>(mut self, hook: F) -> Self
    where
        F: FnOnce(AppState) -> Fut + Send + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.on_start
            .push(Box::new(move |state| Box::pin(hook(state))));
        self
    }

    /// Wrap the finished router, e.g. `|r| r.layer(my_middleware)`.
    pub fn layer(mut self, layer: impl FnOnce(Router) -> Router + Send + 'static) -> Self {
        self.layers.push(Box::new(layer));
        self
    }
}

/// Open the database, wire up the services, apply `ext`, and serve the API on `cfg.bind_addr`
/// until SIGINT/SIGTERM (or stdin closing, with `CEDAR_EXIT_ON_STDIN_EOF=1`). Active runs are
/// cancelled and given [`SHUTDOWN_GRACE`] to finish. Logging is the caller's to set up.
///
/// When the database is encrypted (see [`crate::vault`]) the server first serves locked, and
/// none of the above (extensions included) happens until it is unlocked. Locking it again, or
/// turning encryption on or off, shuts down the same way and then replaces this process with a
/// fresh run of the same program, so in those cases this function does not return.
pub async fn serve(cfg: Config, ext: Extensions) -> Result<()> {
    let keys_path = cedar_vault::db::keys_path(&cfg.database_url)?;
    // Before it waits locked: a crash while encryption was being turned off left it in plain text.
    if let Some(path) = cedar_vault::db::db_path(&cfg.database_url)? {
        match cedar_vault::db::remove_unfinished_copy(&path) {
            Ok(false) => {}
            Ok(true) => tracing::warn!("removed an unfinished copy of the database that a crash left behind"),
            Err(e) => tracing::error!(error = %format!("{e:#}"), "an unfinished copy of the database is still there; remove it by hand"),
        }
    }
    let owner = Instance::of_database(cedar_vault::db::db_path(&cfg.database_url)?.as_deref());
    let key_file = keys_path.as_deref().map(cedar_vault::Vault::load).transpose()?.flatten();
    let opened = match keys_path.as_deref().zip(key_file) {
        None => None,
        Some((keys_path, mut key_file)) => {
            let master = match crate::vault::unlock_from_file(&cfg, keys_path, &key_file) {
                Some(master) => master,
                None => match async {
                    // Nothing plain may be left in memory either. Beside the lock screen, which
                    // doesn't wait for Docker, and only until somebody unlocks.
                    tokio::select! {
                        opened = crate::vault::serve_locked(&cfg, key_file.clone(), shutdown_signal()) => opened,
                        _ = async {
                            crate::sandbox::leftovers::remove_while_locked(&cfg.sandbox.docker_bin, &owner).await;
                            std::future::pending::<()>().await
                        } => unreachable!("pending"),
                    }
                }
                .await?
                {
                    Some(master) => {
                        crate::vault::forget_lock(keys_path);
                        master
                    }
                    // Stopped while locked.
                    None => return Ok(()),
                },
            };
            // After a rotation of the master key: what is still under the old one moves first.
            let previous = key_file.previous_keys(&master, cedar_vault::CEDAR_DB)?;
            if let Some(path) = cedar_vault::db::db_path(&cfg.database_url)? {
                if cedar_vault::db::change_key(&path, &previous, &master.db_key(cedar_vault::CEDAR_DB)).await? {
                    tracing::info!(database = %path.display(), "the database is encrypted under the new key");
                }
            }
            let store = Store::connect_keyed(
                &cfg.database_url,
                Some(&master.db_key(cedar_vault::CEDAR_DB)),
                key_file.may_be_plain(&master, cedar_vault::CEDAR_DB),
            )
            .await
            .context("opening the encrypted database (do the key file and the database belong together?)")?;
            // It is encrypted now, and a plain one found here later is not it.
            if let Err(e) = key_file.set_may_be_plain(&master, cedar_vault::CEDAR_DB, false) {
                tracing::error!(error = %format!("{e:#}"), "could not note in the key file that the database is encrypted; tried again at the next start");
            }
            if let Err(e) = key_file.forget_previous_keys(cedar_vault::CEDAR_DB) {
                tracing::error!(error = %format!("{e:#}"), "could not remove the database's old key from the key file; tried again at the next start");
            }
            Some((store, key_file, master))
        }
    };
    let (store, mut opened) = match opened {
        Some((store, key_file, master)) => (store, Some((key_file, master))),
        None => (Store::connect(&cfg.database_url).await.context("opening the database")?, None),
    };
    if opened.is_some() {
        tracing::info!("the database is encrypted at rest, and unlocked");
    }
    // With encryption on, workspaces are kept in memory and sealed between runs.
    let seal = match (&mut opened, &keys_path) {
        (Some((key_file, master)), Some(keys_path)) => {
            let seal = crate::sandbox::Seal::new(
                master.db_key(cedar_vault::WORKSPACES),
                crate::sandbox::Seal::dir_beside(keys_path),
                cfg.encrypted_workspace_size.clone(),
            )?;
            let previous = key_file.previous_keys(master, cedar_vault::WORKSPACES)?;
            if !previous.is_empty() {
                let moved = match seal.change_key(&previous).await {
                    Ok(n) => key_file.forget_previous_keys(cedar_vault::WORKSPACES).map(|()| n),
                    Err(e) => Err(e),
                };
                match moved {
                    Ok(n) => tracing::info!(count = n, "the sealed workspaces are encrypted under the new key"),
                    Err(e) => tracing::error!(error = %format!("{e:#}"), "not every sealed workspace could move to the new key, and those left can't be opened; tried again at the next start"),
                }
            }
            Some(Arc::new(seal))
        }
        _ => None,
    };
    // Saved credentials are under a key derived from the master key while encryption is on.
    let mut cfg = cfg;
    if let Some((key_file, master)) = &opened {
        cfg.vault_keys.current = Some(*master.db_key(cedar_vault::CREDENTIALS).bytes());
        cfg.vault_keys.previous = key_file.previous_keys(master, cedar_vault::CREDENTIALS)?.iter().map(|k| *k.bytes()).collect();
    }
    {
        let credentials = crate::credentials::Credentials::new(store.clone(), cfg.credential_keys(), cfg.encrypted());
        // What earlier versions kept in their own table moves into the store.
        match credentials.adopt_legacy(cfg.secret_key.as_ref()).await {
            Ok(0) => {}
            Ok(n) => tracing::info!(count = n, "saved integration secrets moved into the credentials store"),
            Err(e) => tracing::error!(error = %format!("{e:#}"), "could not move the saved integration secrets into the credentials store; tried again at the next start"),
        }
        // After encryption was turned on, or the master key rotated: under the current key.
        match credentials.rewrap().await {
            Ok((moved, left)) => {
                if moved > 0 {
                    tracing::info!(count = moved, "saved credentials are wrapped under the current key");
                }
                if left > 0 {
                    tracing::error!(count = left, "saved credentials are under a key this server does not have (another CEDAR_SECRET_KEY?) and can't be read");
                } else if let Some((key_file, _)) = &mut opened {
                    if let Err(e) = key_file.forget_previous_keys(cedar_vault::CREDENTIALS) {
                        tracing::error!(error = %format!("{e:#}"), "could not remove the credentials' old key from the key file; tried again at the next start");
                    }
                }
            }
            Err(e) => tracing::error!(error = %format!("{e:#}"), "could not move saved credentials under the current key; tried again at the next start"),
        }
    }
    let vault = Arc::new(crate::vault::VaultCtl::new(keys_path, opened).with_unlock_file(cfg.unlock_file.is_some()));
    let database_url = cfg.database_url.clone();
    let store_at_exit = store.clone();
    // One client per registered model; Integrations fills it from the registry and keeps it
    // current as admins change it.
    let llm = Arc::new(LlmRouter::new());
    let owner = owner.with_store(store.clone());
    let sandboxes = Sandboxes::new(cfg.sandbox.clone(), store.clone()).with_owner(owner.clone());
    let sandboxes = Arc::new(match seal {
        Some(seal) => sandboxes.with_seal(seal),
        None => sandboxes,
    });
    crate::sandbox::openshell_off_for_encryption(&store, sandboxes.docker_sealing()).await?;
    let sandboxes_at_exit = sandboxes.clone();
    let docker_at_exit = cfg.sandbox.docker_bin.clone();
    let bind_addr = cfg.bind_addr;
    let workspace_ttl = cfg.workspace_ttl;

    tracing::info!(
        web_fetch = cfg.web_fetch,
        browser = cfg.browser.enabled,
        computer = cfg.computer.enabled,
        weather = cfg.weather,
        mcp = ?cfg.mcp_servers.iter().map(|s| s.prefix.as_str()).collect::<Vec<_>>(),
        "tools configured"
    );
    if !cfg.google_api_ignored.is_empty() {
        tracing::warn!(
            variables = ?cfg.google_api_ignored,
            "set to api, which does nothing any more: the Google tools go through Google's MCP servers only. \
             See \"Gmail and Calendar\" in the README for what the Google Cloud project needs, and remove these variables"
        );
    }
    if cfg.browser.enabled {
        tracing::warn!(
            network = %cfg.browser.network,
            "BROWSER is on: only the URLs the model navigates to are checked, so pages the browser \
             reaches by itself (links, redirects, scripts) can reach whatever its Docker network can"
        );
    }
    if cfg.computer.enabled && cfg.computer.native() && !cfg!(feature = "native-computer") {
        // Not a reason to refuse to start: an app that bundles such a cedar would not come up.
        tracing::warn!(
            "COMPUTER_RUNTIME=native, but this cedar was built without the driver for its own \
             computer (build it with `--features native-computer`): the computer tool works a \
             desktop in a container instead"
        );
    } else if cfg.computer.enabled && cfg.computer.native() {
        tracing::warn!(
            "COMPUTER is on with COMPUTER_RUNTIME=native: in attended runs the model can see this \
             computer's screen and use its mouse and keyboard, once the user allows it"
        );
    } else if cfg.computer.enabled && cfg.computer.online() {
        tracing::warn!(
            network = %cfg.computer.network,
            "COMPUTER is on with network access: the model works a full desktop with a web browser, \
             which can reach whatever its Docker network can, and sees the conversation's workspace"
        );
    }
    if cfg.web_fetch_allow_private {
        tracing::warn!(
            "WEB_FETCH_ALLOW_PRIVATE is on: fetch_url and download_file can reach this host and its internal network"
        );
    }

    let Extensions {
        v1_routes,
        public_routes,
        on_start,
        layers,
    } = ext;

    let mut state = AppState::with_owner(cfg, store, llm.clone(), sandboxes, owner.clone())?;
    state.vault = vault.clone();
    state.integrations.attach_router(llm);
    // Loads the model registry and adds the integrations saved through the admin API (keys) to
    // what the environment configures.
    state.integrations.reload().await?;
    let engine = state.integrations.tools().load().search_engine();
    tracing::info!(engine = engine.map_or("none", |e| e.name()), "web_search configured");
    if engine.is_none() && !state.credentials.available() {
        tracing::warn!(
            "none of SEARXNG_URL, LINKUP_API_KEY and BRAVE_API_KEY is set: web_search is disabled \
             and the model cannot search the web"
        );
    }
    if state.cfg.skills {
        // A folder an admin chose (the desktop app's folder picker) wins over SKILLS_DIR.
        match crate::skills::saved_dir(&state.store).await {
            Ok(Some(dir)) => state.skills.set_dir(Some(dir)),
            Ok(None) => {}
            Err(e) => tracing::warn!(error = %format!("{e:#}"), "could not read skills_dir; using SKILLS_DIR"),
        }
        // Read again by every run; checked here so a broken folder is logged where admins look.
        state.skills.check();
    }
    // Before runs are recovered or a request is served, so an extension's tables and tasks are
    // ready for both.
    for hook in on_start {
        hook(state.clone()).await?;
    }
    match state.integrations.models().len() {
        0 => tracing::warn!(
            "no model is registered: runs are refused until an admin adds one (PUT /v1/admin/models/{{id}}, or Settings in the chat UI)"
        ),
        n => tracing::info!(models = n, "model registry loaded"),
    }
    state.manager.recover().await?;
    state.manager.start_janitor(workspace_ttl);
    // Speech to text that is turned on but lacks its files downloads them (see media/speech.rs).
    let media_stop = tokio_util::sync::CancellationToken::new();
    let speech = state.integrations.media().speech.start(media_stop.clone());
    // The image model for this computer, where it suits and is chosen (see media/images/local.rs).
    let images = state.integrations.media().images.local.start(media_stop.clone());
    // The text-to-speech model for this computer, where it is chosen (see media/tts/local.rs).
    let tts = state.integrations.media().tts.local.start(media_stop.clone());
    // Delivers the webhooks of runs that end (and any left undelivered by a previous process).
    let webhooks = state.webhooks.start();

    let listener = tokio::net::TcpListener::bind(bind_addr)
        .await
        .with_context(|| format!("binding {bind_addr}"))?;
    tracing::info!(%bind_addr, "listening");

    // The credential broker has a listener of its own, so a sandbox allowed to reach it can
    // reach nothing else of cedar.
    if let Some(addr) = state.cfg.credential_broker_addr {
        let broker = state.broker.clone();
        let listener = tokio::net::TcpListener::bind(addr).await.with_context(|| format!("CREDENTIAL_BROKER_ADDR: binding {addr}"))?;
        tracing::info!(%addr, "the credential broker is listening, for code in sandboxes");
        tokio::spawn(async move {
            if let Err(e) = axum::serve(listener, crate::credentials::broker::routes(broker)).await {
                tracing::error!(error = %e, "the credential broker stopped");
            }
        });
    }
    let manager = state.manager.clone();
    let on_signal = manager.clone();
    let state_for_shutdown = state.webhooks.clone();
    let restart = vault.clone();
    let mut app = api::router_with(state, v1_routes, public_routes);
    for layer in layers {
        app = layer(app);
    }
    let (stopping, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            tokio::select! {
                _ = shutdown_signal() => {}
                _ = restart.restart_requested() => {}
            }
            tracing::info!("shutting down; cancelling active runs");
            // Cancel runs first: open event streams only close once their run reaches a terminal event.
            on_signal.begin_shutdown();
            let _ = stopping.send(());
        });
    // The shutdown waits for every connection to finish. One that never does (a client holding a
    // request open) must not keep the server from stopping, or from locking.
    tokio::select! {
        served = server => served?,
        _ = async {
            let _ = stopped.await;
            tokio::time::sleep(SHUTDOWN_GRACE).await;
        } => tracing::warn!("some connections were still open; closing them"),
    }

    media_stop.cancel();
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), speech).await;
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), images).await;
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), tts).await;
    manager.drain(SHUTDOWN_GRACE).await;
    // The runs just cancelled have webhooks to send; give them a moment.
    state_webhooks_stop(&state_for_shutdown, webhooks).await;
    // With encryption on, no plain files stay in memory once cedar is gone: a run that was still
    // finishing would leave its sandbox behind.
    if vault.enabled() {
        match tokio::time::timeout(SHUTDOWN_GRACE, crate::sandbox::leftovers::remove(&docker_at_exit, &owner)).await {
            Ok(Ok(0)) => {}
            Ok(Ok(n)) => tracing::warn!(count = n, "removed containers that were still running"),
            Ok(Err(e)) => tracing::warn!(error = %format!("{e:#}"), "could not look for containers that are still running"),
            Err(_) => tracing::warn!("Docker took too long; containers may still be running"),
        }
    }
    if vault.restarting() {
        // Turning encryption off: the sealed workspaces go back on disk first, while the key is
        // still here. If that fails, everything stays encrypted, the key file with it.
        if vault.disabling() {
            match sandboxes_at_exit.unseal_all().await {
                Ok(0) => {}
                Ok(n) => tracing::info!(count = n, "wrote the sealed workspaces back to disk"),
                Err(e) => {
                    tracing::error!(error = %format!("{e:#}"), "could not write the sealed workspaces back (is Docker running?); encryption stays on");
                    vault.keep_encrypted();
                }
            }
        }
        // Lock, or encryption turned on or off: forget the key by becoming a new process.
        store_at_exit.close().await;
        if let Err(e) = vault.before_restart(&database_url).await {
            tracing::error!(error = %format!("{e:#}"), "turning encryption off failed; the database is still encrypted");
        }
        tracing::info!("restarting");
        cedar_vault::restart()?;
    }
    tracing::info!("stopped");
    Ok(())
}

/// Let the worker finish the deliveries that shutdown's cancellations queued, briefly.
async fn state_webhooks_stop(
    webhooks: &Arc<crate::webhooks::Webhooks>,
    worker: tokio::task::JoinHandle<()>,
) {
    if let Err(e) = tokio::time::timeout(Duration::from_secs(2), webhooks.deliver_due()).await {
        tracing::warn!(error = %e, "webhooks were still being delivered at shutdown");
    }
    webhooks.stop();
    let _ = worker.await;
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                sig.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
        _ = stdin_closed() => {
            tracing::info!("stdin closed; the launcher is gone");
        }
    }
}

/// Resolves when stdin reaches end-of-file, if `CEDAR_EXIT_ON_STDIN_EOF=1`. A launcher that holds
/// the other end of a pipe (the macOS app) thereby stops cedar when it quits or crashes, so no
/// server is left behind on the port. Otherwise never resolves.
async fn stdin_closed() {
    if !exit_on_stdin_eof() {
        return std::future::pending().await;
    }
    // A plain thread, not `tokio::io::stdin`: tokio reads stdin on its blocking pool, and dropping
    // the runtime waits for that read, which only ends when the launcher closes the pipe. The
    // launcher keeps it open until the process exits, so every SIGTERM ended in its SIGKILL.
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    std::thread::spawn(move || {
        use std::io::Read;
        let mut stdin = std::io::stdin();
        let mut buf = [0u8; 256];
        loop {
            match stdin.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
        let _ = tx.send(());
    });
    let _ = rx.await;
}

fn exit_on_stdin_eof() -> bool {
    matches!(
        std::env::var("CEDAR_EXIT_ON_STDIN_EOF")
            .as_deref()
            .map(str::trim),
        Ok("1") | Ok("on") | Ok("true") | Ok("yes")
    )
}
