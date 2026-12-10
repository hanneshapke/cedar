//! Starting the server afresh, in place.
//!
//! Locking means forgetting the key, and the sure way for a whole process to forget (with every
//! background task and open database connection it has) is to become a new one. The caller shuts
//! down first, as it would on SIGTERM.

use anyhow::{Context, Result};
use std::process::Command;

/// Replace this process with a new run of the same program and arguments. Only returns on error.
///
/// On Unix this is `exec`: the process id, stdin and the launcher watching it all stay. Elsewhere
/// the new run is a child this process waits for and whose exit code it passes on, so a launcher
/// still sees one process that lives as long as the server does.
pub fn restart() -> Result<std::convert::Infallible> {
    let exe = std::env::current_exe().context("finding this program to restart it")?;
    let mut cmd = Command::new(&exe);
    cmd.args(std::env::args_os().skip(1));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(cmd.exec()).with_context(|| format!("restarting {}", exe.display()))
    }
    #[cfg(not(unix))]
    {
        let status = cmd.status().with_context(|| format!("restarting {}", exe.display()))?;
        std::process::exit(status.code().unwrap_or(1))
    }
}
