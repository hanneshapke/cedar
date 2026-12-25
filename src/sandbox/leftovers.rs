//! Containers an earlier cedar left behind while encryption is on.
//!
//! A workspace in memory (see [`super::seal`]) is there as long as a container mounts it, so a
//! container that outlives cedar (a crash, a run that took longer to stop than the shutdown
//! waits) keeps plain files readable for whoever can use Docker, however locked cedar is. The
//! unlocked server removes leftovers as it starts; this is for one that is locked, which may stay
//! that way for days, and for one that stops.

use super::*;
use std::collections::BTreeSet;

/// What a process that was replaced still had under way: a `docker run` of its own may start a
/// container after the first look.
const LOOK_AGAIN: Duration = Duration::from_secs(20);
/// Docker may be down or still starting.
const RETRY: Duration = Duration::from_secs(10);

/// Remove every container of cedar's that can hold something of a conversation: sandboxes, tool
/// calls, browsers, desktops, and whatever else mounts a workspace. What they changed since the
/// last seal is lost, as it is when the unlocked server finds them. Returns how many there were.
pub async fn remove(docker: &str) -> Result<usize> {
    let ps = |filters: Vec<String>| async move {
        let mut args = vec!["ps".to_string(), "-aq".into()];
        args.extend(filters.into_iter().flat_map(|f| ["--filter".into(), f]));
        docker_checked(docker, &args, DOCKER_CALL_TIMEOUT).await
    };
    let mut ids = BTreeSet::new();
    for label in [docker::LABEL, crate::browser::LABEL, crate::computer::LABEL] {
        ids.extend(ps(vec![format!("label={label}")]).await?.split_whitespace().map(String::from));
    }
    let ls = ["volume", "ls", "-q", "--filter", &format!("label={WORKSPACE_LABEL}")].map(String::from);
    let volumes = docker_checked(docker, &ls, DOCKER_CALL_TIMEOUT).await?;
    let volumes: Vec<String> = volumes.split_whitespace().map(|v| format!("volume={v}")).collect();
    // Filters of the same kind are alternatives. In parts, for the length of a command line.
    for some in volumes.chunks(200) {
        ids.extend(ps(some.to_vec()).await?.split_whitespace().map(String::from));
    }
    if ids.is_empty() {
        return Ok(0);
    }
    // Paused ones (kept for an idle conversation) first run again, as `Sandbox::destroy` does.
    let paused = ps(vec!["status=paused".into()]).await?;
    let paused: Vec<String> = paused.split_whitespace().filter(|id| ids.contains(*id)).map(String::from).collect();
    if !paused.is_empty() {
        let args: Vec<String> = std::iter::once("unpause".into()).chain(paused).collect();
        if let Err(e) = docker_checked(docker, &args, DOCKER_CALL_TIMEOUT).await {
            tracing::warn!(error = %e, "unpausing leftover containers failed");
        }
    }
    let args: Vec<String> = ["rm".into(), "-f".into()].into_iter().chain(ids.iter().cloned()).collect();
    docker_checked(docker, &args, DOCKER_CALL_TIMEOUT).await?;
    Ok(ids.len())
}

/// Remove them while cedar is locked: until Docker has answered, and once more after that. To be
/// dropped when somebody unlocks cedar, whose own containers are not leftovers.
pub async fn remove_while_locked(docker: &str) {
    let mut told = false;
    for again in [false, true] {
        if again {
            tokio::time::sleep(LOOK_AGAIN).await;
        }
        loop {
            match remove(docker).await {
                Ok(0) => break,
                Ok(n) => {
                    tracing::warn!(count = n, "removed containers a previous process left, with the files they had in memory");
                    break;
                }
                Err(e) => {
                    if !std::mem::replace(&mut told, true) {
                        tracing::warn!(
                            error = %format!("{e:#}"),
                            "could not look for containers a previous process left, which may hold plain files in memory; trying again until Docker answers"
                        );
                    }
                }
            }
            tokio::time::sleep(RETRY).await;
        }
    }
}
