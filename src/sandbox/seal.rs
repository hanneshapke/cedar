//! Sealed workspaces: a conversation's files encrypted at rest while encryption is on.
//!
//! With encryption on (see [`crate::vault`]), a workspace volume is a tmpfs: its files are in
//! memory only, never on disk, and only while a container mounts it. Docker mounts such a volume
//! once and shares it between the containers that use it, and drops its files once none does.
//! So the files live as long as the conversation's sandbox (kept, even paused, between turns).
//!
//! At the end of every run the files are *sealed*: a container archives the volume (`tar`) and
//! cedar encrypts the archive as it reads it ([`cedar_vault::stream`]) into
//! `<data dir>/workspaces/<id>.sealed`, under a key derived from the master key. The next sandbox
//! on that workspace, after a restart or once the old one is gone, has them restored into its
//! volume before the agent starts; the files API restores them into a container of its own to
//! read a file. Locking or stopping cedar removes every sandbox, and with them the plain files.
//!
//! Turning encryption on seals the workspaces on disk and removes their volumes (blocks of the
//! old files can stay on the disk, as with the database). Turning it off writes them back to
//! ordinary volumes before the key file goes.

use crate::instance::Instance;
use super::{docker_checked, docker_output, locked_down, volume_name, DOCKER_CALL_TIMEOUT, WORKSPACE_LABEL};
use crate::config::SandboxConfig;
use anyhow::{bail, Context, Result};
use cedar_vault::DbKey;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use uuid::Uuid;

/// How long archiving or restoring one workspace may take.
const MOVE_TIMEOUT: Duration = Duration::from_secs(600);

/// The key and the folder of sealed workspaces, while encryption is on and cedar unlocked.
pub struct Seal {
    key: DbKey,
    dir: PathBuf,
    /// The most a workspace may hold in memory, as tmpfs takes it (`2g`).
    size: String,
}

/// What backs a workspace's volume.
#[derive(Debug, PartialEq, Eq)]
pub enum Backing {
    Missing,
    /// tmpfs: in memory, made while encryption was on.
    Memory,
    /// An ordinary volume: on disk.
    Disk,
}

impl Seal {
    pub fn new(key: DbKey, dir: PathBuf, size: String) -> Result<Self> {
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(Self { key, dir, size })
    }

    /// Where sealed workspaces are kept: `workspaces/` beside the key file.
    pub fn dir_beside(keys_path: &Path) -> PathBuf {
        keys_path.parent().unwrap_or(Path::new(".")).join("workspaces")
    }

    fn path(&self, ws: Uuid) -> PathBuf {
        self.dir.join(format!("{ws}.sealed"))
    }

    pub fn has(&self, ws: Uuid) -> bool {
        self.path(ws).is_file()
    }

    /// Every sealed workspace.
    pub fn sealed(&self) -> Result<Vec<Uuid>> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(&self.dir)? {
            let name = entry?.file_name();
            if let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".sealed")) {
                if let Ok(id) = id.parse() {
                    out.push(id);
                }
            }
        }
        Ok(out)
    }

    /// Delete a workspace's sealed files. Succeeds if there are none.
    pub fn forget(&self, ws: Uuid) -> Result<()> {
        match std::fs::remove_file(self.path(ws)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    /// After the master key was rotated: encrypt every workspace still sealed under one of the
    /// earlier keys `old` under the current one. Returns how many. Fails if one could not be moved
    /// now (a full disk, say), after trying the rest; the old keys are needed until none fails. One
    /// that no key opens is damaged, which it was before too, and is left as it is.
    pub async fn change_key(&self, old: &[DbKey]) -> Result<usize> {
        // Left by a crash, under an earlier key. Nothing is being sealed yet when this runs.
        for entry in std::fs::read_dir(&self.dir)? {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == "sealing") {
                std::fs::remove_file(&path).with_context(|| format!("removing {}", path.display()))?;
            }
        }
        let mut moved = 0;
        let mut failed = None;
        for ws in self.sealed()? {
            match self.change_key_of(ws, old).await {
                Ok(Some(true)) => moved += 1,
                Ok(Some(false)) => {}
                Ok(None) => tracing::error!(workspace_id = %ws, "a sealed workspace opens with no key: it is damaged"),
                Err(e) => failed = Some(e.context(format!("moving workspace {ws} to the new key"))),
            }
        }
        failed.map_or(Ok(moved), Err)
    }

    /// Whether the workspace had to be moved; `None` if nothing opens it.
    async fn change_key_of(&self, ws: Uuid, old: &[DbKey]) -> Result<Option<bool>> {
        for key in old {
            // Read whole first, so that a damaged file is told from a failure to write the new one.
            if self.opens_with(ws, key).await? {
                self.reseal(ws, key).await?;
                return Ok(Some(true));
            }
        }
        Ok(self.opens_with(ws, &self.key).await?.then_some(false))
    }

    async fn opens_with(&self, ws: Uuid, key: &DbKey) -> Result<bool> {
        let file = tokio::io::BufReader::new(tokio::fs::File::open(self.path(ws)).await?);
        match cedar_vault::stream::open(key.bytes(), ws.as_bytes(), file, tokio::io::sink()).await {
            Ok(_) => Ok(true),
            Err(e) if e.chain().any(|c| c.is::<std::io::Error>()) => Err(e),
            Err(_) => Ok(false),
        }
    }

    async fn reseal(&self, ws: Uuid, old: &DbKey) -> Result<()> {
        let input = tokio::io::BufReader::new(tokio::fs::File::open(self.path(ws)).await?);
        let tmp = self.path(ws).with_extension("sealing");
        let mut out = tokio::io::BufWriter::new(tokio::fs::File::from_std(private_file(&tmp)?));
        let (plain_in, plain_out) = tokio::io::duplex(4 * cedar_vault::stream::CHUNK);
        let (opened, sealed) = tokio::join!(
            cedar_vault::stream::open(old.bytes(), ws.as_bytes(), input, plain_in),
            cedar_vault::stream::seal(self.key.bytes(), ws.as_bytes(), plain_out, &mut out),
        );
        // The writing side's error first: it is what makes the reading side fail.
        let done = match sealed.and(opened) {
            Ok(_) => out.into_inner().sync_all().await.map_err(Into::into),
            Err(e) => Err(e),
        };
        if let Err(e) = done {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        std::fs::rename(&tmp, self.path(ws))?;
        Ok(())
    }

    /// `docker volume create` options for a workspace kept in memory, owned by the agent's user.
    pub fn volume_options(&self) -> Vec<String> {
        [
            "--driver",
            "local",
            "--opt",
            "type=tmpfs",
            "--opt",
            "device=tmpfs",
            "--opt",
            &format!("o=size={},uid=1000,gid=1000,mode=0700", self.size),
        ]
        .map(String::from)
        .to_vec()
    }

    /// Archive the workspace's volume and encrypt it into its sealed file, replacing the last one
    /// only once the new one is whole.
    pub async fn seal(&self, docker: &str, cfg: &SandboxConfig, ws: Uuid) -> Result<()> {
        let mut args = vec!["run".to_string(), "--rm".into()];
        args.extend(locked_down(cfg, "none", "64"));
        args.extend(
            ["-v", &format!("{}:/workspace:ro", volume_name(ws)), &cfg.image, "tar", "-C", "/workspace", "-cf", "-", "."]
                .map(String::from),
        );
        let mut child = Command::new(docker)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("failed to run `{docker}`"))?;
        let stdout = child.stdout.take().expect("piped");
        let mut stderr = child.stderr.take().expect("piped");
        let tmp = self.path(ws).with_extension("sealing");
        let file = private_file(&tmp)?;
        let work = async {
            let mut out = tokio::io::BufWriter::new(tokio::fs::File::from_std(file));
            let sealed = cedar_vault::stream::seal(self.key.bytes(), ws.as_bytes(), stdout, &mut out).await;
            let mut err = Vec::new();
            let _ = stderr.read_to_end(&mut err).await;
            let status = child.wait().await?;
            sealed?;
            if !status.success() {
                bail!("archiving workspace {ws} failed ({status}): {}", String::from_utf8_lossy(&err).trim());
            }
            out.into_inner().sync_all().await?;
            Ok(())
        };
        let done = match tokio::time::timeout(MOVE_TIMEOUT, work).await {
            Ok(done) => done,
            Err(_) => Err(anyhow::anyhow!("archiving workspace {ws} took too long")),
        };
        if let Err(e) = done {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        std::fs::rename(&tmp, self.path(ws))?;
        Ok(())
    }

    /// Decrypt the sealed files into the workspace's volume, in a container that then runs
    /// `script` (with `args` as `$1`...) on them, as the files API's scripts expect. `read_only`
    /// is not possible here: the container writes the files it restores.
    pub async fn restore(
        &self,
        docker: &str,
        cfg: &SandboxConfig,
        ws: Uuid,
        script: &str,
        args: &[&str],
    ) -> Result<std::process::Output> {
        let script = format!("tar -C /workspace -xf - || exit 4\n{script}");
        let mut run = vec!["run".to_string(), "--rm".into(), "-i".into()];
        run.extend(locked_down(cfg, "none", "64"));
        run.extend(
            ["-w", "/workspace", "-v", &format!("{}:/workspace", volume_name(ws)), &cfg.image, "sh", "-c", &script, "sh"]
                .map(String::from),
        );
        run.extend(args.iter().map(|a| a.to_string()));
        let mut child = Command::new(docker)
            .args(&run)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("failed to run `{docker}`"))?;
        let mut stdin = child.stdin.take().expect("piped");
        let sealed = tokio::fs::File::open(self.path(ws)).await.context("opening the sealed workspace")?;
        let feed = async {
            let opened = cedar_vault::stream::open(self.key.bytes(), ws.as_bytes(), tokio::io::BufReader::new(sealed), &mut stdin).await;
            drop(stdin);
            opened
        };
        let work = async {
            let (opened, output) = tokio::join!(feed, child.wait_with_output());
            let output = output?;
            opened.with_context(|| format!("restoring workspace {ws}"))?;
            if output.status.code() == Some(4) {
                bail!("restoring workspace {ws} failed: {}", String::from_utf8_lossy(&output.stderr).trim());
            }
            Ok(output)
        };
        tokio::time::timeout(MOVE_TIMEOUT, work)
            .await
            .map_err(|_| anyhow::anyhow!("restoring workspace {ws} took too long"))?
    }

    /// Make a volume for `ws` that keeps its files in memory.
    pub async fn create_volume(&self, docker: &str, owner: &Instance, ws: Uuid) -> Result<()> {
        let mut args = vec!["volume".to_string(), "create".into()];
        args.extend(self.volume_options());
        args.extend(["--label".to_string(), format!("{WORKSPACE_LABEL}={ws}"), volume_name(ws)]);
        docker_checked(docker, &owner.mark(args), DOCKER_CALL_TIMEOUT).await?;
        Ok(())
    }
}

/// What backs the workspace's volume.
pub async fn backing(docker: &str, ws: Uuid) -> Result<Backing> {
    let args = ["volume", "inspect", "--format", "{{json .Options}}", &volume_name(ws)].map(String::from);
    let out = docker_output(docker, &args, DOCKER_CALL_TIMEOUT).await?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        if stderr.contains("no such volume") || stderr.contains("No such volume") {
            return Ok(Backing::Missing);
        }
        bail!("`docker volume inspect` failed ({}): {}", out.status, stderr.trim());
    }
    let options: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
    Ok(if options["type"] == "tmpfs" { Backing::Memory } else { Backing::Disk })
}

/// Whether a running (or paused) container mounts the workspace's volume, so that its files are
/// there to read or to seal. With none, a volume in memory is empty.
pub async fn held(docker: &str, ws: Uuid) -> Result<bool> {
    let args = ["ps", "-q", "--filter", &format!("volume={}", volume_name(ws))].map(String::from);
    Ok(!docker_checked(docker, &args, DOCKER_CALL_TIMEOUT).await?.trim().is_empty())
}

/// A new file only its owner may read, for the archive as it is written.
fn private_file(path: &Path) -> Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path).with_context(|| format!("creating {}", path.display()))
}
