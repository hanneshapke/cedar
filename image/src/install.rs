//! Getting stable-diffusion.cpp and the model onto the disk: download (picking up where an
//! earlier try stopped), check against the pinned size and SHA-256, unpack. Nothing needs
//! administrator rights; everything goes under one folder the caller names:
//!
//! ```text
//! <root>/runtime/<release>-<platform>/   sd-cli and the libraries it loads
//! <root>/models/<model>/                 the model's three files
//! <root>/downloads/                      the archive on its way, removed once unpacked
//! ```

use crate::release::{Asset, Manifest, Part, Platform, MODEL_ID};
pub use cedar_llama::install::{Error, Event};
use cedar_llama::install::{fetch, have, need_space, unpack};
use std::path::{Path, PathBuf};
use tokio_util::sync::CancellationToken;

fn io(what: &str, path: &Path, e: std::io::Error) -> Error {
    Error::Io(format!("{what} {}: {e}", path.display()))
}

/// The folder a release of stable-diffusion.cpp is unpacked into.
pub fn runtime_dir(root: &Path, manifest: &Manifest, platform: Platform) -> PathBuf {
    root.join("runtime").join(format!("{}-{}", manifest.runtime, platform.id()))
}

/// The program of the pinned release, if that release is installed.
pub fn installed_runtime(root: &Path, manifest: &Manifest, platform: Platform) -> Option<PathBuf> {
    let exe = runtime_dir(root, manifest, platform).join(platform.exe());
    exe.is_file().then_some(exe)
}

/// The model on the disk: what the program is given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelFiles {
    pub diffusion: PathBuf,
    pub vae: PathBuf,
    pub llm: PathBuf,
}

impl ModelFiles {
    pub fn of(&self, part: Part) -> &Path {
        match part {
            Part::Diffusion => &self.diffusion,
            Part::Vae => &self.vae,
            Part::Llm => &self.llm,
        }
    }
}

/// The folder the model's files are kept in.
pub fn model_dir(root: &Path) -> PathBuf {
    root.join("models").join(MODEL_ID)
}

fn model_files(root: &Path, manifest: &Manifest) -> ModelFiles {
    let dir = model_dir(root);
    let path = |part: Part| {
        let file = manifest.model().iter().find(|(p, _)| *p == part).map(|(_, a)| a.name.as_str());
        dir.join(file.unwrap_or_default())
    };
    ModelFiles { diffusion: path(Part::Diffusion), vae: path(Part::Vae), llm: path(Part::Llm) }
}

/// The model's files, if all of them are fully downloaded. A file has its name only once its
/// hash was checked, so the size is all that is looked at here.
pub fn installed_model(root: &Path, manifest: &Manifest) -> Option<ModelFiles> {
    let dir = model_dir(root);
    let whole = |(_, file): &(Part, Asset)| {
        std::fs::metadata(dir.join(&file.name)).is_ok_and(|m| m.is_file() && m.len() == file.size)
    };
    manifest.model().iter().all(whole).then(|| model_files(root, manifest))
}

async fn fetch_all(files: &[(Asset, PathBuf)], cancel: &CancellationToken, on_event: &impl Fn(Event)) -> Result<(), Error> {
    let total: u64 = files.iter().map(|(a, _)| a.size).sum();
    let mut before = 0;
    for (asset, dest) in files {
        fetch(&asset.url, dest, asset.size, &asset.sha256, cancel, |got| match got {
            Some(got) => on_event(Event::Downloading { got: before + got, total }),
            None => on_event(Event::Checking),
        })
        .await?;
        before += asset.size;
    }
    Ok(())
}

#[cfg(unix)]
fn make_runnable(exe: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(exe, std::fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn make_runnable(_exe: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Installs the pinned release of stable-diffusion.cpp under `root` and returns its program.
/// Already there: nothing is downloaded. The folder gets its name only once everything is
/// unpacked, so a try that stopped halfway is never taken for an install; other releases are
/// removed at the end.
pub async fn install_runtime(
    manifest: &Manifest,
    platform: Platform,
    root: &Path,
    cancel: &CancellationToken,
    on_event: impl Fn(Event),
) -> Result<PathBuf, Error> {
    if let Some(exe) = installed_runtime(root, manifest, platform) {
        return Ok(exe);
    }
    let archive = manifest.archive(platform).cloned().ok_or_else(|| {
        Error::Unpack(format!("stable-diffusion.cpp {} has no build for {}", manifest.runtime, platform.id()))
    })?;
    let downloads = root.join("downloads");
    let dest = downloads.join(&archive.name);
    let done = have(&dest, archive.size).await;
    // The archive, and about three times its size unpacked.
    need_space(root, (archive.size - done) + 3 * archive.size)?;
    fetch_all(&[(archive, dest.clone())], cancel, &on_event).await?;

    on_event(Event::Unpacking);
    let dir = runtime_dir(root, manifest, platform);
    let staging = dir.with_extension("tmp");
    let unpacked = {
        let staging = staging.clone();
        tokio::task::spawn_blocking(move || {
            let _ = std::fs::remove_dir_all(&staging);
            unpack(&dest, &staging)?;
            let exe = staging.join(platform.exe());
            if !exe.is_file() || !staging.join(platform.library()).is_file() {
                return Err(Error::Unpack(format!("the archive has no {} or not its {}", platform.exe(), platform.library())));
            }
            make_runnable(&exe).map_err(|e| io("making runnable", &exe, e))
        })
        .await
        .map_err(|e| Error::Io(e.to_string()))?
    };
    if let Err(e) = unpacked {
        let _ = tokio::fs::remove_dir_all(&staging).await;
        return Err(e);
    }
    let _ = tokio::fs::remove_dir_all(&dir).await;
    tokio::fs::rename(&staging, &dir).await.map_err(|e| io("saving", &dir, e))?;

    // The archive, and whatever an earlier version of Cedar installed.
    let _ = tokio::fs::remove_dir_all(&downloads).await;
    if let Ok(mut entries) = tokio::fs::read_dir(root.join("runtime")).await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            if entry.path() != dir {
                let _ = tokio::fs::remove_dir_all(entry.path()).await;
            }
        }
    }
    Ok(dir.join(platform.exe()))
}

/// Downloads the model into its folder under `root` and says where its files are. Files of a
/// model an earlier version of Cedar pinned are removed once this one is whole.
pub async fn install_model(
    manifest: &Manifest,
    root: &Path,
    cancel: &CancellationToken,
    on_event: impl Fn(Event),
) -> Result<ModelFiles, Error> {
    let dir = model_dir(root);
    let files: Vec<(Asset, PathBuf)> = manifest.model().iter().map(|(_, f)| (f.clone(), dir.join(&f.name))).collect();
    let total: u64 = files.iter().map(|(a, _)| a.size).sum();
    let mut on_disk = 0;
    for (asset, dest) in &files {
        on_disk += have(dest, asset.size).await;
    }
    if on_disk < total {
        need_space(&dir, total - on_disk)?;
    }
    fetch_all(&files, cancel, &on_event).await?;
    if let Ok(mut entries) = tokio::fs::read_dir(&dir).await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            if !files.iter().any(|(_, dest)| *dest == entry.path()) {
                let _ = tokio::fs::remove_file(entry.path()).await;
            }
        }
    }
    Ok(model_files(root, manifest))
}

/// Deletes everything that was installed or half downloaded. A folder that is not there is fine.
pub async fn remove(root: &Path) -> Result<(), Error> {
    for part in ["runtime", "models", "downloads"] {
        let dir = root.join(part);
        match tokio::fs::remove_dir_all(&dir).await {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io("deleting", &dir, e)),
        }
    }
    Ok(())
}
