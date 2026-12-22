//! Reading text aloud on this computer (the `cedar-voice` crate): Supertonic 3, run by sherpa-onnx
//! on the processor. Off until an admin chooses it. Choosing it downloads the program and the
//! model (about 180 MB, pinned by size and SHA-256) into `TTS_DIR`; after that a text is read
//! aloud by running that program on it. The text goes nowhere else, and neither it nor the sound
//! is logged or kept here. With `TTS_COMMAND` the server's owner names a program of their own
//! instead; nothing is downloaded then.

use anyhow::{anyhow, bail, Result};
use cedar_voice::install::{self, Event};
use cedar_voice::release::{self, Manifest, Platform};
use cedar_voice::speak::{self, Engine};
use cedar_voice::wav::Audio;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// Speech on its way out of the program; emptied when the server starts.
const SCRATCH_DIR: &str = "tmp";

#[derive(Default)]
struct Inner {
    enabled: bool,
    /// The install under way, if any.
    installing: Option<CancellationToken>,
    step: Option<&'static str>,
    got: u64,
    error: Option<String>,
}

/// The text-to-speech model on this computer: whether it is chosen, what is installed, and the
/// one text being read.
pub struct Local {
    root: PathBuf,
    command: Option<PathBuf>,
    manifest: Manifest,
    platform: Option<Platform>,
    inner: Mutex<Inner>,
    /// One text at a time: the model uses several processor cores for seconds.
    busy: tokio::sync::Mutex<()>,
    /// One download at a time.
    downloading: tokio::sync::Mutex<()>,
}

impl Local {
    /// The model kept under `root`. Whether it is chosen is in the database (see
    /// [`crate::integrations::Integrations::reload`]).
    pub fn open(root: PathBuf, command: Option<PathBuf>) -> Self {
        Self::with_manifest(root, command, Manifest::pinned_speaking(), Platform::current())
    }

    /// As [`Local::open`], with what is installed and for which kind of computer named (tests).
    pub fn with_manifest(root: PathBuf, command: Option<PathBuf>, manifest: Manifest, platform: Option<Platform>) -> Self {
        let _ = std::fs::remove_dir_all(root.join(SCRATCH_DIR));
        Self { root, command, manifest, platform, inner: Mutex::default(), busy: tokio::sync::Mutex::default(), downloading: tokio::sync::Mutex::default() }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether text can be read aloud here at all.
    pub fn supported(&self) -> bool {
        self.command.is_some() || self.platform.is_some()
    }

    /// Whether the server runs a program of its owner's own.
    pub fn custom(&self) -> bool {
        self.command.is_some()
    }

    pub fn unsupported_reason(&self) -> String {
        "Cedar has no text-to-speech program for this kind of computer (TTS_COMMAND can name one)".into()
    }

    /// What reads aloud, if it is all on the disk.
    fn engine(&self) -> Option<Engine> {
        if let Some(command) = &self.command {
            return Some(Engine::Command(command.clone()));
        }
        Some(Engine::Sherpa {
            exe: install::installed_runtime(&self.root, &self.manifest, self.platform?)?,
            model: install::installed_model(&self.root, &self.manifest)?,
        })
    }

    fn download_bytes(&self) -> u64 {
        self.platform.and_then(|p| self.manifest.download_size(p)).unwrap_or(0)
    }

    /// Whether it is chosen (it may still be downloading).
    pub fn enabled(&self) -> bool {
        self.supported() && self.lock().enabled
    }

    /// Whether its download is under way.
    pub fn installing(&self) -> bool {
        self.lock().installing.is_some()
    }

    /// The `local` part of `GET /v1/tts`.
    pub fn status(&self) -> Value {
        let custom = self.custom();
        let model = json!({ "label": release::TTS_MODEL_LABEL, "author": release::TTS_MODEL_AUTHOR,
                            "license": release::TTS_MODEL_LICENSE, "languages": release::TTS_LANGUAGES });
        let runtime = format!("sherpa-onnx {}", self.manifest.runtime);
        if !self.supported() {
            return json!({ "state": "unsupported", "reason": self.unsupported_reason(), "enabled": false,
                           "installed": false, "custom": false, "model": model, "runtime": runtime });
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
            "installed": ready,
            // The server runs a program of its owner's own; nothing is downloaded.
            "custom": custom,
            // Bytes a first install downloads.
            "download_bytes": if custom { 0 } else { self.download_bytes() },
            "model": model,
            "runtime": runtime,
        });
        // What the owner's own program calls its voices is not known here.
        if !custom {
            status["voices"] = json!(release::TTS_VOICE_NAMES);
        }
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

    /// Chooses the model here, downloading what is missing in the background, or not, which stops
    /// a download under way and keeps what is on the disk. `again` is an admin asking for it now:
    /// a download that failed before is tried again.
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
        // No text is being read while the program is deleted under it.
        let _busy = self.busy.lock().await;
        let _one = self.downloading.lock().await;
        install::remove(&self.root).await.map_err(|e| e.to_string())
    }

    /// Starts the download if the model is chosen and something is missing; returns the task.
    pub fn ensure_installed(self: &Arc<Self>) -> Option<JoinHandle<()>> {
        let platform = self.platform?;
        if self.command.is_some() || self.engine().is_some() {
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
                tracing::warn!(error = %e, "installing the text-to-speech model failed");
                inner.error = Some(e.to_string());
            }
        }))
    }

    async fn install(&self, platform: Platform, cancel: &CancellationToken) -> Result<(), install::Error> {
        // One bar for both downloads: the program first, then the model after it.
        let wheels: u64 = self.manifest.wheels(platform).map(|w| w.iter().map(|a| a.size).sum()).unwrap_or(0);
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
            inner.got = wheels;
        }
        install::install_model(&self.manifest, &self.root, cancel, report(wheels)).await?;
        Ok(())
    }

    /// Reads the pieces of a text aloud, one after the other, and says what did. Waits its turn
    /// behind the text being read.
    pub async fn speak(&self, pieces: &[String], voice: Option<&str>, language: Option<&str>) -> Result<(Vec<Audio>, String)> {
        let _busy = self.busy.lock().await;
        // Looked up only now: it may have been removed while this text waited its turn.
        let (enabled, installing) = {
            let inner = self.lock();
            (inner.enabled, inner.installing.is_some())
        };
        if !enabled || !self.supported() {
            bail!("text to speech on this computer is turned off");
        }
        let Some(engine) = self.engine() else {
            if installing {
                bail!("the text-to-speech model is still being downloaded; try again in a few minutes");
            }
            bail!("the text-to-speech model is not installed: its download did not finish (Settings, Voice)");
        };
        let mut sounds = Vec::with_capacity(pieces.len());
        for piece in pieces {
            let id = uuid::Uuid::new_v4().to_string();
            let sound = speak::speak(&engine, piece, voice, language, &self.root.join(SCRATCH_DIR), &id).await.map_err(|e| {
                tracing::warn!(error = %e, "reading a text aloud failed");
                anyhow!("{e}")
            })?;
            sounds.push(sound);
        }
        let mut made_by = match engine {
            Engine::Command(_) => "the text-to-speech program of this server".to_string(),
            Engine::Sherpa { .. } => format!("{} on this computer", release::TTS_MODEL_LABEL),
        };
        if let Some(voice) = voice {
            made_by.push_str(&format!(", voice {voice}"));
        }
        Ok((sounds, made_by))
    }

    /// Stops a download under way with `stop`, when the server does; what arrived stays, and the
    /// next start continues it (see [`Local::set_enabled`], which loading the choice calls).
    pub fn start(self: &Arc<Self>, stop: CancellationToken) -> JoinHandle<()> {
        let local = self.clone();
        tokio::spawn(async move {
            stop.cancelled().await;
            if let Some(cancel) = local.lock().installing.clone() {
                cancel.cancel();
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_until_chosen() {
        let root = std::env::temp_dir().join(format!("cedar-tts-local-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let open = |command: Option<&str>, platform| Arc::new(Local::with_manifest(root.clone(), command.map(PathBuf::from), Manifest::pinned_speaking(), platform));
        let nowhere = open(None, None).status();
        assert_eq!(nowhere["state"], "unsupported");
        assert!(nowhere["reason"].as_str().unwrap().contains("TTS_COMMAND"));

        let here = open(None, Some(Platform::LinuxX64));
        let status = here.status();
        assert_eq!((status["state"].as_str(), status["installed"].as_bool(), status["custom"].as_bool()), (Some("off"), Some(false), Some(false)), "{status}");
        assert!(status["download_bytes"].as_u64().unwrap() > 100_000_000);
        assert_eq!(status["voices"].as_array().unwrap().len(), 10);
        assert!(!here.enabled() && !root.exists());

        // The owner's own program is ready as soon as it is chosen.
        let own = open(Some("/usr/local/bin/speak"), None);
        own.set_enabled(true, true);
        let status = own.status();
        assert_eq!((status["state"].as_str(), status["custom"].as_bool(), status["download_bytes"].as_u64()), (Some("ready"), Some(true), Some(0)), "{status}");
        assert_eq!(status["voices"], Value::Null);
        assert!(own.enabled());
    }
}
