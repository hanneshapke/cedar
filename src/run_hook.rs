//! Optional operator-owned preflight, independent of the model's tool choices.

use crate::{agent::AgentError, models::Run};
use anyhow::{ensure, Result};
use serde::Deserialize;
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};
use tokio_util::sync::CancellationToken;

#[derive(Deserialize)]
struct Output {
    additional_context: String,
}

pub async fn context(
    path: &Path,
    run: &Run,
    limit: usize,
    timeout: Duration,
    cancel: &CancellationToken,
) -> Result<String, AgentError> {
    let work = async {
        let mut child = Command::new(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let input = serde_json::to_vec(run)?;
        let write = async move {
            stdin.write_all(&input).await?;
            drop(stdin); // The hook may wait for EOF before reading the JSON.
            Ok::<_, anyhow::Error>(())
        };
        let read = async {
            let mut output = Vec::new();
            stdout
                .take(limit.saturating_add(1) as u64)
                .read_to_end(&mut output)
                .await?;
            ensure!(
                output.len() <= limit,
                "output exceeds TOOL_OUTPUT_MAX_BYTES"
            );
            Ok::<_, anyhow::Error>(output)
        };
        let (_, output, status) = tokio::try_join!(write, read, async {
            child.wait().await.map_err(anyhow::Error::from)
        })?;
        ensure!(status.success(), "process exited with {status}");
        // Neither a command's diagnostics nor malformed output belongs in a run's error.
        let output: Output =
            serde_json::from_slice(&output).map_err(|_| anyhow::anyhow!("invalid JSON output"))?;
        Ok::<_, anyhow::Error>(output.additional_context)
    };
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(AgentError::Cancelled),
        result = tokio::time::timeout(timeout, work) => match result {
            Ok(Ok(context)) => Ok(context),
            Ok(Err(error)) => {
                tracing::warn!(run_id = %run.id, %error, "before-run hook failed");
                Err(AgentError::Failed("before-run hook failed; check the operator's hook".into()))
            }
            Err(_) => Err(AgentError::Failed("before-run hook timed out".into())),
        }
    }
}
