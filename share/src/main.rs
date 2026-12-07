//! cedar-share: serve the share page's API (the default), or run one sweep (`sweep`).
//! See share/README.md.

use anyhow::{bail, Context, Result};
use cedar_share::config::Config;
use cedar_share::doubleword::HttpDoubleword;
use cedar_share::github::HttpGitHub;
use cedar_share::program::Program;
use cedar_share::x::OEmbedX;
use cedar_share::{router, AppState};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    let cfg = Config::from_env()?;
    let github = Arc::new(HttpGitHub::new(&cfg)?);
    let dw = Arc::new(HttpDoubleword::new(&cfg)?);
    let program = Arc::new(Program::open(cfg, github, Arc::new(OEmbedX::new()?), dw).await?);
    match std::env::args().nth(1).as_deref() {
        Some("sweep") => println!("{}", program.sweep().await?),
        None | Some("serve") => serve(program).await?,
        Some(other) => bail!("unknown command {other:?}; use: serve (default), sweep"),
    }
    Ok(())
}

async fn serve(program: Arc<Program>) -> Result<()> {
    let bind_addr = program.cfg.bind_addr;
    let every = program.cfg.sweep_minutes;
    if every > 0 {
        let p = program.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(every * 60));
            loop {
                tick.tick().await;
                match p.sweep().await {
                    Ok(report) => tracing::info!("sweep: {report}"),
                    Err(e) => tracing::error!("sweep failed: {e:#}"),
                }
            }
        });
    }
    let listener = tokio::net::TcpListener::bind(bind_addr)
        .await
        .with_context(|| format!("binding {bind_addr}"))?;
    tracing::info!("listening on {bind_addr}");
    axum::serve(
        listener,
        router(AppState::new(program)).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await?;
    Ok(())
}
