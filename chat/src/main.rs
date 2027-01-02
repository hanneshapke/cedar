//! cedar-chat: a web chat for a cedar server.
//!
//! Run:  CEDAR_API_KEY=devkey cargo run -p cedar-chat   then open http://127.0.0.1:3000
//! See chat/README.md for configuration.

use anyhow::{Context, Result};
use cedar_chat::api::{self, AppState};
use cedar_chat::config::Config;
use cedar_chat::{notify, private, schedule, slack, update, vault};
use cedar_chat::store::Store;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<()> {
    // For scripts/cedar-update.sh, which compares the installed version with the release's.
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("cedar-chat {}", update::VERSION);
        return Ok(());
    }
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,sqlx=warn")))
        .init();

    // Before any connection is made or key is read: the TLS provider with the post-quantum key
    // exchange, and no core dumps of a process that holds the database's key.
    cedar_vault::tls::install();
    tracing::info!(
        memory = cedar_vault::harden::process(),
        tls_key_exchange = cedar_vault::tls::preferred_key_exchange().as_deref().unwrap_or("default"),
        "process hardened"
    );
    let cfg = Config::from_env()?;
    let bind_addr = cfg.bind_addr;
    if cfg.access_token.is_none() && !bind_addr.ip().is_loopback() {
        tracing::warn!(%bind_addr, "CHAT_ACCESS_TOKEN is not set: anyone who can reach this address can use the agent");
    }
    // Voice input moved to cedar (0.15), which the agent's transcribe_audio shares it with.
    for (old, new) in [("CHAT_VOICE_DIR", "VOICE_DIR"), ("CHAT_VOICE_COMMAND", "VOICE_COMMAND")] {
        if std::env::var(old).is_ok_and(|v| !v.trim().is_empty()) {
            tracing::warn!("{old} is no longer read: cedar runs speech to text now, so set {new} on cedar instead");
        }
    }
    tracing::info!(cedar_url = %cfg.cedar_url, "using cedar server");
    // Cedar says whether the databases are encrypted. While it is locked, so is this server:
    // it serves the lock screen and nothing below runs (see vault.rs).
    let cedar = cedar_chat::cedar::CedarClient::new(&cfg.cedar_url, &cfg.cedar_api_key)?;
    let key = match vault::start(&cfg, &cedar, shutdown_signal()).await? {
        vault::Start::Open(key) => key,
        vault::Start::Stop => return Ok(()),
    };
    let store = Store::connect_keyed(&cfg.database_url, key.as_ref()).await?;
    if key.is_some() {
        tracing::info!("the database is encrypted at rest, and unlocked");
        vault::note_encrypted(&cedar, key.as_ref()).await;
    }
    let db_path = cedar_vault::db::db_path(&cfg.database_url)?;
    let mut state = AppState::new(cfg, store.clone())?;
    state.vault = std::sync::Arc::new(vault::VaultLink::new(key.map(|k| k.key), db_path));

    // Scheduled agents run from this process: due schedules are started in the background.
    let stop = CancellationToken::new();
    let scheduler = schedule::start(state.clone(), stop.clone());
    // Finished runs are learned from cedar's event stream, so a response that ends while no
    // tab is open is still marked unread and announced.
    let notifier = notify::start(state.clone(), stop.clone());
    // Private conversations nobody ended are deleted once they have been idle for a while.
    let private = private::start(state.clone(), stop.clone());
    // A newer release, for the page's banner (see update.rs).
    let updates = update::start(state.clone(), stop.clone());
    // Slack, when its app is set up: messages to the app become conversations (see slack.rs).
    let slack = slack::start(state.clone(), stop.clone());
    // Cedar locking, or its encryption being turned on or off, restarts this server to match.
    let lock_watch = vault::watch(state.clone(), stop.clone());

    let listener = tokio::net::TcpListener::bind(bind_addr).await.with_context(|| format!("binding {bind_addr}"))?;
    tracing::info!("open http://{bind_addr}");
    let streams = state.shutdown.clone();
    let link = state.vault.clone();
    let restart = link.clone();
    axum::serve(listener, api::router(state))
        .with_graceful_shutdown(async move {
            tokio::select! {
                _ = shutdown_signal() => {}
                _ = restart.restart_requested() => {}
            }
            tracing::info!("shutting down");
            // End the event streams first: the shutdown waits for every connection to close, and
            // theirs never would.
            streams.cancel();
        })
        .await?;

    // Let a tick that is starting runs finish recording them.
    stop.cancel();
    if tokio::time::timeout(Duration::from_secs(10), scheduler).await.is_err() {
        tracing::warn!("the scheduler was still starting runs at shutdown");
    }
    let _ = tokio::time::timeout(Duration::from_secs(2), notifier).await;
    let _ = tokio::time::timeout(Duration::from_secs(2), private).await;
    let _ = tokio::time::timeout(Duration::from_secs(2), updates).await;
    let _ = tokio::time::timeout(Duration::from_secs(2), slack).await;
    let _ = tokio::time::timeout(Duration::from_secs(2), lock_watch).await;
    if link.restarting() {
        // Locked, or encryption turned on or off: forget the key by becoming a new process.
        store.close().await;
        if let Err(e) = link.before_restart(&cedar).await {
            tracing::error!(error = %format!("{e:#}"), "turning encryption off did not finish");
        }
        tracing::info!("restarting");
        cedar_vault::restart()?;
    }
    Ok(())
}

/// Ctrl-C, SIGTERM (what systemd and the macOS app send), or, with `CEDAR_EXIT_ON_STDIN_EOF=1`,
/// stdin reaching end-of-file because the launcher holding the pipe is gone.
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

async fn stdin_closed() {
    let on = matches!(
        std::env::var("CEDAR_EXIT_ON_STDIN_EOF").as_deref().map(str::trim),
        Ok("1") | Ok("on") | Ok("true") | Ok("yes")
    );
    if !on {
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
