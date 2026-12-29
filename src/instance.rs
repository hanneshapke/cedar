//! Which containers and workspaces on a Docker daemon are this cedar's.
//!
//! Another cedar, with a database of its own, may use the same daemon: a second one to try
//! something out, or the desktop app beside a server. Each cleans up what an earlier process of
//! its own left behind, so what it makes says whose it is (the [`LABEL`] label), and it only ever
//! removes, seals or unseals what is its own. The id is kept in a file beside the database rather
//! than in it, so that a cedar whose database is still locked knows it too.

use crate::sandbox::{docker_checked, DOCKER_CALL_TIMEOUT};
use crate::store::Store;
use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// The label with the id of the cedar that made a container, a volume or an OpenShell sandbox.
pub const LABEL: &str = "cedar.instance";

/// This cedar, as the owner of what it makes. The default owns everything cedar's on the daemon,
/// for code that uses the sandboxes without a server.
#[derive(Clone, Default)]
pub struct Instance {
    id: Option<String>,
    /// Tells whether something without the label (made by an earlier version) is ours: its run or
    /// workspace is in our database. Without it, as while that is locked, such a thing isn't ours.
    store: Option<Store>,
}

/// Where the id of the cedar with the database at `path` is kept.
fn id_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".instance");
    path.with_file_name(name)
}

fn read_or_create(path: &Path) -> Result<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            if let Ok(id) = text.trim().parse::<Uuid>() {
                return Ok(id.to_string());
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    }
    let id = Uuid::new_v4().to_string();
    std::fs::write(path, format!("{id}\n")).with_context(|| format!("writing {}", path.display()))?;
    Ok(id)
}

impl Instance {
    /// The cedar whose database is at `path`; `None` for one in memory, which is nobody's twice.
    pub fn of_database(path: Option<&Path>) -> Self {
        let id = match path {
            None => Uuid::new_v4().to_string(),
            Some(path) => read_or_create(&id_path(path)).unwrap_or_else(|e| {
                tracing::warn!(error = %format!("{e:#}"), "could not keep this cedar's id beside its database; its path stands in");
                let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
                hex::encode(&Sha256::digest(path.to_string_lossy().as_bytes())[..16])
            }),
        };
        Self { id: Some(id), store: None }
    }

    /// With its database open.
    pub fn with_store(mut self, store: Store) -> Self {
        self.store = Some(store);
        self
    }

    /// This cedar's id, `None` when it owns everything.
    pub fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    /// The label that marks something as this cedar's.
    pub fn label(&self) -> Option<String> {
        self.id.as_ref().map(|id| format!("{LABEL}={id}"))
    }

    /// The arguments of a `docker run` or `docker volume create`, with that label.
    pub fn mark(&self, mut args: Vec<String>) -> Vec<String> {
        if let Some(label) = self.label() {
            let at = if args.first().is_some_and(|a| a == "volume") { 2 } else { 1 };
            args.splice(at..at, ["--label".to_string(), label]);
        }
        args
    }

    /// Whether something labelled with `instance` (empty when it has no such label), for the run or
    /// workspace `id`, is this cedar's.
    async fn owns(&self, instance: &str, id: &str) -> Result<bool> {
        let Some(own) = &self.id else { return Ok(true) };
        if !instance.is_empty() {
            return Ok(instance == own);
        }
        match (&self.store, id.parse()) {
            (Some(store), Ok(id)) => store.knows_run_or_workspace(id).await,
            _ => Ok(false),
        }
    }

    /// Whether an OpenShell sandbox without the label is this cedar's, going by the end of its
    /// run's id, which is in its name.
    pub(crate) async fn owns_run_ending(&self, end: &str) -> Result<bool> {
        match (&self.id, &self.store) {
            (None, _) => Ok(true),
            (_, Some(store)) => store.knows_run_ending(end).await,
            _ => Ok(false),
        }
    }

    /// The first column of what `list` (a `docker ps` or `docker volume ls`) finds with `label`
    /// (whose value is a run's or a workspace's id), without what isn't this cedar's.
    async fn owned(&self, docker: &str, list: &[&str], column: &str, label: &str) -> Result<Vec<String>> {
        let mut args: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        args.extend([
            "--filter".into(),
            format!("label={label}"),
            "--format".into(),
            format!("{{{{.{column}}}}}\t{{{{.Label \"{LABEL}\"}}}}\t{{{{.Label \"{label}\"}}}}"),
        ]);
        let mut owned = Vec::new();
        for line in docker_checked(docker, &args, DOCKER_CALL_TIMEOUT).await?.lines() {
            let mut fields = line.split('\t').map(str::trim);
            let mut next = || fields.next().unwrap_or_default();
            let (name, instance, id) = (next(), next(), next());
            if !name.is_empty() && self.owns(instance, id).await? {
                owned.push(name.to_string());
            }
        }
        Ok(owned)
    }

    /// The ids of this cedar's containers with `label`, running or not.
    pub async fn containers(&self, docker: &str, label: &str) -> Result<Vec<String>> {
        self.owned(docker, &["ps", "-a"], "ID", label).await
    }

    /// The names of this cedar's volumes with `label`.
    pub async fn volumes(&self, docker: &str, label: &str) -> Result<Vec<String>> {
        self.owned(docker, &["volume", "ls"], "Name", label).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_id_is_kept_beside_the_database() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.db"), dir.path().join("b.db"));
        let id = |path: &Path| Instance::of_database(Some(path)).id.unwrap();
        let first = id(&a);
        assert_eq!(id(&a), first);
        assert_eq!(std::fs::read_to_string(dir.path().join("a.db.instance")).unwrap().trim(), first);
        assert_ne!(id(&b), first);
        assert_ne!(Instance::of_database(None).id, Instance::of_database(None).id);
        // A file that says nothing usable gets a new id; a folder that can't hold one, the path's.
        std::fs::write(dir.path().join("a.db.instance"), "").unwrap();
        assert_ne!(id(&a), first);
        let nowhere = dir.path().join("missing/a.db");
        assert_eq!(id(&nowhere), id(&nowhere));
        assert_eq!(id(&nowhere).len(), 32);
    }

    #[test]
    fn what_it_makes_is_marked() {
        let args = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        let owner = Instance { id: Some("me".into()), store: None };
        assert_eq!(owner.mark(args("run -d img")).join(" "), "run --label cedar.instance=me -d img");
        assert_eq!(owner.mark(args("volume create v")).join(" "), "volume create --label cedar.instance=me v");
        assert_eq!(Instance::default().mark(args("run -d img")).join(" "), "run -d img");
    }

    #[tokio::test]
    async fn only_what_is_its_own_is_found() {
        let store = Store::connect("sqlite::memory:").await.unwrap();
        let run = store.insert_run(&crate::store::tests::new_run("a"), 5).await.unwrap().unwrap();
        let other = Uuid::now_v7().to_string();
        let mine = Instance { id: Some("me".into()), store: Some(store.clone()) };
        for (instance, id, owned) in [
            ("me", other.as_str(), true),
            ("them", &run.id.to_string(), false),
            // Made by an older version: ours if our database has its run or workspace.
            ("", &run.id.to_string(), true),
            ("", &run.workspace_id.to_string(), true),
            ("", &other, false),
            ("", "", false),
        ] {
            assert_eq!(mine.owns(instance, id).await.unwrap(), owned, "{instance:?} {id}");
        }
        let hex = run.id.simple().to_string();
        assert!(mine.owns_run_ending(&hex[16..]).await.unwrap());
        assert!(!mine.owns_run_ending("0000000000000000").await.unwrap());
        let locked = Instance { id: Some("me".into()), store: None };
        assert!(!locked.owns("", &run.id.to_string()).await.unwrap());
        assert!(locked.owns("me", "").await.unwrap());
        assert!(Instance::default().owns("them", "").await.unwrap());
    }
}
