//! Making pictures on this computer (the `cedar-image` crate): Z-Image Turbo, run by
//! stable-diffusion.cpp. Off until an admin chooses it. Choosing it downloads the program and
//! the model (about 6.7 GB, pinned by size and SHA-256) into `IMAGE_DIR`; after that a picture
//! is made by running that program on the description. The description goes nowhere else, and
//! neither it nor the picture is logged or kept here.
//!
//! Cedar installs it only where a picture takes seconds, not a quarter of an hour: on a
//! graphics card with enough memory (see [`fit`]). The program is started for each picture and
//! ends with it, so between pictures the card is the chat model's alone. With `IMAGE_COMMAND`
//! the server's owner names a program of their own instead; nothing is downloaded then.

use super::{Picture, Request};
use anyhow::{anyhow, bail, Result};
use cedar_image::generate::{self, Engine, Job};
use cedar_image::install::{self, Event};
use cedar_image::release::{self, Manifest, Platform};
use cedar_llama::gpu::Gpu;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// Pictures on their way out of the program; emptied when the server starts.
const SCRATCH_DIR: &str = "tmp";

/// How the installed program is run on this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fit {
    /// The graphics card has memory of its own, which the model's parts take turns in.
    pub offload: bool,
}

/// Whether this computer makes a picture in reasonable time, and if not, why: said to the
/// person in Settings. `glibc` is the C library's version on Linux.
pub fn fit(platform: Platform, gpus: &[Gpu], glibc: Option<(u32, u32)>) -> Result<Fit, String> {
    if platform == Platform::LinuxX64 {
        let (major, minor) = release::LINUX_GLIBC;
        match glibc {
            Some(has) if has >= release::LINUX_GLIBC => {}
            Some((a, b)) => return Err(format!("The image program needs glibc {major}.{minor} or newer (Ubuntu 26.04); this system has {a}.{b}")),
            None => return Err(format!("The image program needs glibc {major}.{minor} or newer (Ubuntu 26.04)")),
        }
    }
    let Some(gpu) = gpus.iter().max_by_key(|g| g.memory_mb) else {
        return Err("Making pictures here needs a graphics card, and Cedar found none it can use".into());
    };
    let gb = |mb: u64| (mb + 512) / 1024;
    if gpu.unified {
        if gpu.memory_mb < release::MIN_UNIFIED_MB {
            return Err(format!("Making pictures here needs a Mac with {} GB of memory or more; this one has {} GB", gb(release::MIN_UNIFIED_MB), gb(gpu.memory_mb)));
        }
        return Ok(Fit { offload: false });
    }
    if gpu.memory_mb < release::MIN_GPU_MB {
        return Err(format!("Making pictures here needs a graphics card with {} GB of memory or more; {} has {} GB", gb(release::MIN_GPU_MB), gpu.name, gb(gpu.memory_mb)));
    }
    Ok(Fit { offload: true })
}

#[derive(Default)]
struct Inner {
    enabled: bool,
    /// The install under way, if any.
    installing: Option<CancellationToken>,
    step: Option<&'static str>,
    got: u64,
    error: Option<String>,
}

/// The image model on this computer: whether it is chosen, what is installed, and the one
/// picture being made.
pub struct Local {
    root: PathBuf,
    command: Option<PathBuf>,
    manifest: Manifest,
    platform: Option<Platform>,
    /// What looking at this computer found; nothing until the server has looked.
    fit: Mutex<Option<Result<Fit, String>>>,
    inner: Mutex<Inner>,
    /// One picture at a time: each takes the whole graphics card.
    busy: tokio::sync::Mutex<()>,
    /// One download at a time.
    downloading: tokio::sync::Mutex<()>,
}

impl Local {
    /// The image model kept under `root`. Whether it is chosen is in the database (see
    /// [`crate::integrations::Integrations::reload`]).
    pub fn open(root: PathBuf, command: Option<PathBuf>) -> Self {
        Self::with_manifest(root, command, Manifest::pinned(), Platform::current(), None)
    }

    /// As [`Local::open`], with what is installed, for which kind of computer and what the
    /// computer is like named (tests).
    pub fn with_manifest(root: PathBuf, command: Option<PathBuf>, manifest: Manifest, platform: Option<Platform>, fit: Option<Result<Fit, String>>) -> Self {
        let _ = std::fs::remove_dir_all(root.join(SCRATCH_DIR));
        Self { root, command, manifest, platform, fit: Mutex::new(fit), inner: Mutex::default(), busy: tokio::sync::Mutex::default(), downloading: tokio::sync::Mutex::default() }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn fit(&self) -> Option<Result<Fit, String>> {
        self.fit.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Looks at this computer's graphics card once, to know whether Cedar installs its image
    /// model here. Not needed with a program of the owner's own.
    pub async fn look(&self) {
        let Some(platform) = self.platform else { return };
        if self.command.is_some() || self.fit().is_some() {
            return;
        }
        let gpus = cedar_llama::probe::machine().await.map(|m| m.gpus).unwrap_or_default();
        let glibc = if platform == Platform::LinuxX64 {
            let out = tokio::process::Command::new("getconf").arg("GNU_LIBC_VERSION").stdin(std::process::Stdio::null()).output().await;
            out.ok().and_then(|o| release::parse_glibc(&String::from_utf8_lossy(&o.stdout)))
        } else {
            None
        };
        let found = fit(platform, &gpus, glibc);
        if let Err(reason) = &found {
            tracing::info!(%reason, "no image model is installed on this computer");
        }
        *self.fit.lock().unwrap_or_else(|e| e.into_inner()) = Some(found);
    }

    /// Whether pictures can be made here at all.
    pub fn supported(&self) -> bool {
        self.command.is_some() || (self.platform.is_some() && matches!(self.fit(), Some(Ok(_))))
    }

    pub fn unsupported_reason(&self) -> String {
        match (self.platform, self.fit()) {
            (None, _) => "Cedar has no image model for this kind of computer (IMAGE_COMMAND can name a program)".into(),
            (_, Some(Err(reason))) => reason,
            _ => "Cedar has not looked at this computer's graphics card yet".into(),
        }
    }

    /// What makes pictures, if it is all on the disk.
    fn engine(&self) -> Option<Engine> {
        if let Some(command) = &self.command {
            return Some(Engine::Command(command.clone()));
        }
        let platform = self.platform?;
        let Some(Ok(fit)) = self.fit() else { return None };
        Some(Engine::Sd {
            exe: install::installed_runtime(&self.root, &self.manifest, platform)?,
            model: install::installed_model(&self.root, &self.manifest)?,
            offload: fit.offload,
        })
    }

    fn download_bytes(&self) -> u64 {
        self.platform.and_then(|p| self.manifest.download_size(p)).unwrap_or(0)
    }

    /// Whether the files are on the disk, whatever this computer is like.
    fn on_disk(&self) -> bool {
        self.platform.is_some_and(|p| install::installed_runtime(&self.root, &self.manifest, p).is_some())
            && install::installed_model(&self.root, &self.manifest).is_some()
    }

    /// Whether it is chosen (it may still be downloading).
    pub fn enabled(&self) -> bool {
        self.supported() && self.lock().enabled
    }

    /// The `local` part of `GET /v1/images`.
    pub fn status(&self) -> Value {
        let custom = self.command.is_some();
        let model = json!({ "label": release::MODEL_LABEL, "author": release::MODEL_AUTHOR, "license": release::MODEL_LICENSE });
        let runtime = format!("stable-diffusion.cpp {}", self.manifest.runtime);
        if !self.supported() {
            return json!({ "state": "unsupported", "reason": self.unsupported_reason(), "enabled": false,
                           "installed": !custom && self.on_disk(), "custom": false, "model": model, "runtime": runtime });
        }
        let ready = self.engine().is_some();
        let inner = self.lock();
        let state = match () {
            _ if !inner.enabled => "off",
            _ if inner.installing.is_some() => "installing",
            _ if ready => "ready",
            _ => "failed",
        };
        let mut status = json!({
            "state": state,
            "enabled": inner.enabled,
            // Whether the files are on the disk (they stay when it is turned off, until removed).
            "installed": custom || ready,
            // The server runs a program of its owner's own; nothing is downloaded.
            "custom": custom,
            // Bytes a first install downloads.
            "download_bytes": if custom { 0 } else { self.download_bytes() },
            "model": model,
            "runtime": runtime,
        });
        if state == "installing" {
            status["step"] = json!(inner.step.unwrap_or("downloading"));
            status["got"] = json!(inner.got);
            status["total"] = json!(self.download_bytes());
        }
        if state == "failed" {
            status["error"] = json!(inner.error.clone().unwrap_or_else(|| "the download did not finish".into()));
        }
        status
    }

    /// Chooses the image model here, downloading what is missing in the background, or not,
    /// which stops a download under way and keeps what is on the disk. `again` is an admin
    /// asking for it now: a download that failed before is tried again.
    pub fn set_enabled(self: &Arc<Self>, enabled: bool, again: bool) {
        let stopped = {
            let mut inner = self.lock();
            inner.enabled = enabled;
            if again || !enabled {
                inner.error = None;
            }
            if enabled { None } else { inner.installing.take() }
        };
        if let Some(cancel) = stopped {
            cancel.cancel();
        }
        if enabled && self.lock().error.is_none() {
            self.ensure_installed();
        }
    }

    /// Deletes what was downloaded; the caller has turned it off.
    pub async fn remove(self: &Arc<Self>) -> Result<(), String> {
        self.set_enabled(false, false);
        // No picture is being made while the program is deleted under it.
        let _busy = self.busy.lock().await;
        let _one = self.downloading.lock().await;
        install::remove(&self.root).await.map_err(|e| e.to_string())
    }

    /// Starts the download if the model is chosen and something is missing; returns the task.
    pub fn ensure_installed(self: &Arc<Self>) -> Option<JoinHandle<()>> {
        let platform = self.platform?;
        if self.command.is_some() || !self.supported() || self.engine().is_some() {
            return None;
        }
        let cancel = CancellationToken::new();
        {
            let mut inner = self.lock();
            if !inner.enabled || inner.installing.is_some() {
                return None;
            }
            inner.installing = Some(cancel.clone());
            inner.step = None;
            inner.got = 0;
            inner.error = None;
        }
        let local = self.clone();
        Some(tokio::spawn(async move {
            let result = {
                let _one = local.downloading.lock().await;
                local.install(platform, &cancel).await
            };
            let mut inner = local.lock();
            // Turned off meanwhile: the install that was cancelled is not this server's state.
            if cancel.is_cancelled() {
                return;
            }
            inner.installing = None;
            if let Err(e) = result {
                tracing::warn!(error = %e, "installing the image model failed");
                inner.error = Some(e.to_string());
            }
        }))
    }

    async fn install(&self, platform: Platform, cancel: &CancellationToken) -> Result<(), install::Error> {
        // One bar for both downloads: the program first, then the model after it.
        let archive = self.manifest.archive(platform).map(|a| a.size).unwrap_or(0);
        let report = |before: u64| {
            move |event: Event| {
                let mut inner = self.lock();
                match event {
                    Event::Downloading { got, .. } => {
                        inner.step = Some("downloading");
                        inner.got = before + got;
                    }
                    Event::Checking => inner.step = Some("checking"),
                    Event::Unpacking => inner.step = Some("unpacking"),
                }
            }
        };
        install::install_runtime(&self.manifest, platform, &self.root, cancel, report(0)).await?;
        {
            let mut inner = self.lock();
            inner.step = Some("downloading");
            inner.got = archive;
        }
        install::install_model(&self.manifest, &self.root, cancel, report(archive)).await?;
        Ok(())
    }

    /// Makes one picture. Waits its turn behind the one being made.
    pub async fn generate(&self, request: &Request) -> Result<Picture> {
        let _busy = self.busy.lock().await;
        // Looked up only now: it may have been removed while this picture waited its turn.
        let (enabled, installing) = {
            let inner = self.lock();
            (inner.enabled, inner.installing.is_some())
        };
        if !enabled || !self.supported() {
            bail!("making pictures on this computer is turned off");
        }
        let Some(engine) = self.engine() else {
            if installing {
                bail!("the image model is still being downloaded; try again in a while");
            }
            bail!("the image model is not installed: its download did not finish (Settings, Pictures)");
        };
        let (width, height) = request.aspect.size();
        let job = Job { prompt: request.prompt.clone(), width, height, seed: request.seed };
        let id = uuid::Uuid::new_v4().to_string();
        let bytes = generate::generate(&engine, &job, &self.root.join(SCRATCH_DIR), &id).await.map_err(|e| {
            tracing::warn!(error = %e, "making a picture failed");
            anyhow!("{e}")
        })?;
        let made_by = match engine {
            Engine::Command(_) => "the image program of this server".to_string(),
            Engine::Sd { .. } => format!("{} on this computer", release::MODEL_LABEL),
        };
        Ok(Picture { bytes, made_by })
    }

    /// When the server starts: looks at the computer, and an image model that is chosen but
    /// lacks files gets them. That is the case after an update of Cedar that pins a newer
    /// release, and after a download the last run did not finish. The download stops with
    /// `stop`; what arrived stays.
    pub fn start(self: &Arc<Self>, stop: CancellationToken) -> JoinHandle<()> {
        let local = self.clone();
        tokio::spawn(async move {
            local.look().await;
            let Some(install) = local.ensure_installed() else { return };
            tokio::select! {
                _ = stop.cancelled() => {
                    if let Some(cancel) = local.lock().installing.clone() {
                        cancel.cancel();
                    }
                }
                _ = install => {}
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cedar_llama::gpu::Vendor;

    #[test]
    fn where_cedar_installs_its_image_model() {
        let card = |mb| vec![Gpu::dedicated(Vendor::Nvidia, "RTX 4060", mb)];
        assert_eq!(fit(Platform::WindowsX64, &card(8188), None), Ok(Fit { offload: true }));
        assert_eq!(fit(Platform::LinuxX64, &card(8188), Some((2, 43))), Ok(Fit { offload: true }));
        // A Mac's graphics memory is the machine's own.
        assert_eq!(fit(Platform::MacosArm64, &[Gpu::apple(16 << 30)], None), Ok(Fit { offload: false }));
        for (found, why) in [
            (fit(Platform::WindowsX64, &[], None), "found none"),
            (fit(Platform::WindowsX64, &card(4096), None), "RTX 4060 has 4 GB"),
            (fit(Platform::MacosArm64, &[Gpu::apple(8 << 30)], None), "this one has 8 GB"),
            (fit(Platform::LinuxX64, &card(24564), Some((2, 39))), "this system has 2.39"),
            (fit(Platform::LinuxX64, &card(24564), None), "glibc 2.43"),
        ] {
            let reason = found.unwrap_err();
            assert!(reason.contains(why), "{reason}");
        }
    }

    #[test]
    fn off_until_chosen() {
        let root = std::env::temp_dir().join(format!("cedar-images-local-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let open = |command: Option<&str>, platform, fit| Arc::new(Local::with_manifest(root.clone(), command.map(PathBuf::from), Manifest::pinned(), platform, fit));
        // Before the server has looked, and where the computer does not suit, nothing is offered.
        let unseen = open(None, Some(Platform::LinuxX64), None);
        assert_eq!((unseen.supported(), unseen.status()["state"].as_str().map(str::to_string)), (false, Some("unsupported".into())));
        let weak = open(None, Some(Platform::WindowsX64), Some(Err("too small".into())));
        assert_eq!(weak.status()["reason"], "too small");
        assert_eq!(open(None, None, None).status()["reason"].as_str().map(|r| r.contains("IMAGE_COMMAND")), Some(true));

        let fits = open(None, Some(Platform::MacosArm64), Some(Ok(Fit { offload: false })));
        let status = fits.status();
        assert_eq!((status["state"].as_str(), status["installed"].as_bool(), status["custom"].as_bool()), (Some("off"), Some(false), Some(false)), "{status}");
        assert!(status["download_bytes"].as_u64().unwrap() > 6_000_000_000);
        assert_eq!(status["model"], json!({ "label": "Z-Image Turbo", "author": "Alibaba (Tongyi-MAI)", "license": "Apache-2.0" }));
        assert!(!fits.enabled() && !root.exists());

        // The owner's own program is ready as soon as it is chosen.
        let own = open(Some("/usr/local/bin/draw"), None, None);
        assert_eq!(own.status()["state"], "off");
        own.set_enabled(true, true);
        let status = own.status();
        assert_eq!((status["state"].as_str(), status["custom"].as_bool(), status["download_bytes"].as_u64()), (Some("ready"), Some(true), Some(0)), "{status}");
        assert!(own.enabled());
    }
}
