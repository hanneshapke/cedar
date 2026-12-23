//! Speech to text on this computer (the `cedar-voice` crate), when an admin chose it (see
//! [`super`]). Choosing it downloads sherpa-onnx and NVIDIA's Parakeet TDT 0.6B
//! v3 (about 700 MB, pinned by size and SHA-256) into `VOICE_DIR`; after that a recording is
//! written down by running that program on it. A recording goes nowhere else, is kept only
//! while the program runs, and neither it nor the text is logged here.
//!
//! Whether it is wanted is kept in `state.json` in that folder too, so that servers sharing the
//! folder find the model there; the server's choice of where recordings are written down is in
//! its database (see [`crate::integrations::Integrations::reload`]). With `VOICE_COMMAND` the
//! server's owner names a program of their own instead; nothing is downloaded then.

use cedar_voice::install::{self, Event};
use cedar_voice::release::{self, Manifest, Platform};
use cedar_voice::transcribe::{self, Engine, Sentence};
use cedar_voice::wav;
use serde::Serialize;
pub use super::Refusal;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

const STATE_FILE: &str = "state.json";
/// Recordings on their way through the program; emptied when the server starts.
const SCRATCH_DIR: &str = "tmp";

/// How far a download is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Downloading,
    Checking,
    Unpacking,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Cedar installs nothing on this kind of computer, and no program was named.
    Unsupported,
    Off,
    Installing,
    Ready,
    /// Turned on, but the download or the unpacking failed; `error` says why.
    Failed,
}

/// The model, as the page names it and its licence asks.
#[derive(Debug, Clone, Serialize)]
pub struct ModelInfo {
    pub label: &'static str,
    pub author: &'static str,
    pub license: &'static str,
    pub languages: &'static [&'static str],
}

/// How it stands on this computer: part of what `GET /v1/speech` answers.
#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub state: State,
    pub enabled: bool,
    /// Whether the files are on the disk (they stay when voice is turned off, until removed).
    pub installed: bool,
    /// The server runs a program of its owner's own; nothing is downloaded.
    pub custom: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<Step>,
    /// Bytes on the disk so far and in all, while installing.
    pub got: u64,
    pub total: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Bytes a first install downloads.
    pub download_bytes: u64,
    pub model: ModelInfo,
    /// The sherpa-onnx release that runs the model.
    pub runtime: String,
    /// The longest recording that is written down.
    pub max_seconds: u32,
}

#[derive(Default)]
struct Progress {
    step: Option<Step>,
    got: u64,
}

#[derive(Default)]
struct Inner {
    enabled: bool,
    /// The install under way, if any.
    installing: Option<CancellationToken>,
    progress: Progress,
    error: Option<String>,
}

/// Speech to text on this computer: whether it is wanted, what is installed, and the one
/// recording being written down.
pub struct Local {
    root: PathBuf,
    command: Option<PathBuf>,
    manifest: Manifest,
    platform: Option<Platform>,
    inner: Mutex<Inner>,
    /// One recording at a time: the model uses several processor cores for seconds.
    busy: tokio::sync::Mutex<()>,
    /// One download at a time: one that was stopped has let go of its files before the next,
    /// started by turning voice on again, continues them.
    downloading: tokio::sync::Mutex<()>,
}

impl Local {
    /// The voice input kept under `root`, as it was left: on or off.
    pub fn open(root: PathBuf, command: Option<PathBuf>) -> Self {
        Self::with_manifest(root, command, Manifest::pinned(), Platform::current())
    }

    /// As [`Local::open`], with what is installed and for which kind of computer named (tests).
    pub fn with_manifest(root: PathBuf, command: Option<PathBuf>, manifest: Manifest, platform: Option<Platform>) -> Self {
        let enabled = std::fs::read_to_string(root.join(STATE_FILE))
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .and_then(|v| v.get("enabled")?.as_bool())
            .unwrap_or(false);
        let _ = std::fs::remove_dir_all(root.join(SCRATCH_DIR));
        Self { root, command, manifest, platform, inner: Mutex::new(Inner { enabled, ..Inner::default() }), busy: tokio::sync::Mutex::default(), downloading: tokio::sync::Mutex::default() }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn supported(&self) -> bool {
        self.command.is_some() || self.platform.is_some()
    }

    /// What writes recordings down, if it is all on the disk.
    fn engine(&self) -> Option<Engine> {
        if let Some(command) = &self.command {
            return Some(Engine::Command(command.clone()));
        }
        let platform = self.platform?;
        Some(Engine::Sherpa {
            exe: install::installed_runtime(&self.root, &self.manifest, platform)?,
            model: install::ModelFiles::in_dir(&install::installed_model(&self.root, &self.manifest)?),
        })
    }

    fn download_bytes(&self) -> u64 {
        self.platform.and_then(|p| self.manifest.download_size(p)).unwrap_or(0)
    }

    pub fn status(&self) -> Status {
        let installed = self.engine().is_some();
        let inner = self.lock();
        let state = match () {
            _ if !self.supported() => State::Unsupported,
            _ if !inner.enabled => State::Off,
            _ if inner.installing.is_some() => State::Installing,
            _ if installed => State::Ready,
            _ => State::Failed,
        };
        let installing = state == State::Installing;
        Status {
            state,
            enabled: inner.enabled,
            installed,
            custom: self.command.is_some(),
            step: if installing { inner.progress.step } else { None },
            got: if installing { inner.progress.got } else { 0 },
            total: if installing { self.download_bytes() } else { 0 },
            error: if state == State::Failed { Some(inner.error.clone().unwrap_or_else(|| "the download did not finish".into())) } else { None },
            download_bytes: self.download_bytes(),
            model: ModelInfo { label: release::MODEL_LABEL, author: release::MODEL_AUTHOR, license: release::MODEL_LICENSE, languages: &release::MODEL_LANGUAGES },
            runtime: format!("sherpa-onnx {}", self.manifest.runtime),
            max_seconds: wav::MAX_SECONDS,
        }
    }

    async fn save(&self, enabled: bool) -> std::io::Result<()> {
        tokio::fs::create_dir_all(&self.root).await?;
        tokio::fs::write(self.root.join(STATE_FILE), serde_json::json!({ "enabled": enabled }).to_string()).await
    }

    /// Turns voice input on, downloading what is missing in the background, or off, which stops
    /// a download under way and keeps what is on the disk.
    pub async fn set_enabled(self: &Arc<Self>, enabled: bool) -> std::io::Result<()> {
        self.save(enabled).await?;
        let stopped = {
            let mut inner = self.lock();
            inner.enabled = enabled;
            inner.error = None;
            if enabled { None } else { inner.installing.take() }
        };
        if let Some(cancel) = stopped {
            cancel.cancel();
        }
        if enabled {
            self.ensure_installed();
        }
        Ok(())
    }

    /// Turns voice input off and deletes what was downloaded.
    pub async fn remove(self: &Arc<Self>) -> Result<(), String> {
        self.set_enabled(false).await.map_err(|e| e.to_string())?;
        // No recording is being written down while the program is deleted under it.
        let _busy = self.busy.lock().await;
        install::remove(&self.root).await.map_err(|e| e.to_string())
    }

    /// Starts the download if voice input is on and something is missing; returns the task.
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
            inner.progress = Progress::default();
            inner.error = None;
        }
        let voice = self.clone();
        Some(tokio::spawn(async move {
            let result = {
                let _one = voice.downloading.lock().await;
                voice.install(platform, &cancel).await
            };
            let mut inner = voice.lock();
            // Turned off meanwhile: the install that was cancelled is not this server's state.
            if cancel.is_cancelled() {
                return;
            }
            inner.installing = None;
            if let Err(e) = result {
                tracing::warn!(error = %e, "installing voice input failed");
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
                    Event::Downloading { got, .. } => inner.progress = Progress { step: Some(Step::Downloading), got: before + got },
                    Event::Checking => inner.progress.step = Some(Step::Checking),
                    Event::Unpacking => inner.progress.step = Some(Step::Unpacking),
                }
            }
        };
        install::install_runtime(&self.manifest, platform, &self.root, cancel, report(0)).await?;
        self.lock().progress = Progress { step: Some(Step::Downloading), got: wheels };
        install::install_model(&self.manifest, &self.root, cancel, report(wheels)).await?;
        Ok(())
    }

    /// What writes recordings down right now, or why nothing does.
    fn ready_engine(&self) -> Result<Engine, Refusal> {
        let (enabled, installing) = {
            let inner = self.lock();
            (inner.enabled, inner.installing.is_some())
        };
        if !enabled {
            return Err(Refusal::NotReady);
        }
        match self.engine() {
            Some(engine) => Ok(engine),
            None if installing => Err(Refusal::Installing),
            None => Err(Refusal::NotReady),
        }
    }

    /// Whether it can be had here at all: Cedar installs it on this kind of computer, or the
    /// owner named a program.
    pub fn available(&self) -> bool {
        self.supported()
    }

    /// Whether it is wanted, as `state.json` has it (it may still be downloading).
    pub fn wanted(&self) -> bool {
        self.lock().enabled
    }

    /// Whether it is turned on (it may still be downloading).
    pub fn enabled(&self) -> bool {
        self.supported() && self.lock().enabled
    }

    /// Writes down what is said in a dictated WAV recording. Returns the text, empty for silence.
    pub async fn transcribe(&self, recording: &[u8]) -> Result<String, Refusal> {
        if !self.lock().enabled {
            return Err(Refusal::NotReady);
        }
        let audio = wav::parse(recording).map_err(Refusal::Audio)?;
        let _busy = self.busy.lock().await;
        // Looked up only now: it may have been removed while this recording waited its turn.
        let engine = self.ready_engine()?;
        let id = uuid::Uuid::new_v4().to_string();
        match transcribe::transcribe(&engine, &audio, &self.root.join(SCRATCH_DIR), &id).await {
            Ok(text) => Ok(text),
            Err(e) => {
                tracing::warn!(error = %e, seconds = audio.seconds(), "writing a recording down failed");
                Err(Refusal::Failed(e.to_string()))
            }
        }
    }

    /// Writes down a longer recording, such as a part of a file the agent was given: it is cut
    /// at its pauses and written down piece by piece. Each sentence comes with the second it
    /// starts at, counted from `offset`.
    pub async fn transcribe_long(&self, audio: &wav::Audio, offset: f32) -> Result<Vec<Sentence>, Refusal> {
        let _busy = self.busy.lock().await;
        let engine = self.ready_engine()?;
        let pieces: Vec<wav::Piece> = wav::split(audio)
            .into_iter()
            .map(|mut piece| {
                piece.start += offset;
                piece
            })
            .collect();
        let id = uuid::Uuid::new_v4().to_string();
        match transcribe::transcribe_pieces(&engine, &pieces, &self.root.join(SCRATCH_DIR), &id, |_| {}).await {
            Ok(sentences) => Ok(sentences),
            Err(e) => {
                tracing::warn!(error = %e, seconds = audio.seconds(), "writing a recording down failed");
                Err(Refusal::Failed(e.to_string()))
            }
        }
    }
}

/// A folder beside the database, where what is downloaded is kept unless the environment
/// names another place. Beside the desktop app's databases that is the app's own data folder.
pub fn dir_beside(database_url: &str, name: &str) -> PathBuf {
    let path = database_url.strip_prefix("sqlite://").or_else(|| database_url.strip_prefix("sqlite:")).unwrap_or(database_url);
    let path = path.split('?').next().unwrap_or(path);
    let beside = if path.is_empty() || path.starts_with(':') { None } else { Path::new(path).parent() };
    beside.filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(Path::new(".")).join(name)
}

impl Local {
    /// When the server starts: speech to text that is on but lacks files gets them. That is the
    /// case after an update of Cedar that pins a newer sherpa-onnx, and after a download the
    /// last run did not finish. The download stops with `stop`; what arrived stays.
    pub fn start(self: &Arc<Self>, stop: CancellationToken) -> JoinHandle<()> {
        let speech = self.clone();
        tokio::spawn(async move {
            let Some(install) = speech.ensure_installed() else { return };
            tokio::select! {
                _ = stop.cancelled() => {
                    if let Some(cancel) = speech.lock().installing.clone() {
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

    #[test]
    fn the_folder_beside_the_database() {
        assert_eq!(dir_beside("sqlite://cedar-chat.db", "voice"), Path::new("./voice"));
        assert_eq!(dir_beside("sqlite:///var/lib/cedar/chat.db", "voice"), Path::new("/var/lib/cedar/voice"));
        assert_eq!(dir_beside("sqlite:///var/lib/cedar/chat.db?mode=rwc", "voice"), Path::new("/var/lib/cedar/voice"));
        assert_eq!(dir_beside("sqlite:data/chat.db", "voice"), Path::new("data/voice"));
        assert_eq!(dir_beside("sqlite::memory:", "voice"), Path::new("./voice"));
        assert_eq!(dir_beside("/srv/chat.db", "voice"), Path::new("/srv/voice"));
    }

    #[test]
    fn off_until_turned_on_and_remembered() {
        let root = std::env::temp_dir().join(format!("cedar-speech-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let voice = Local::with_manifest(root.clone(), None, Manifest::pinned(), Some(Platform::LinuxX64));
        let status = voice.status();
        assert_eq!((status.state, status.enabled, status.installed), (State::Off, false, false));
        assert!(status.download_bytes > 600_000_000);
        // Opening it wrote nothing.
        assert!(!root.exists());

        std::fs::create_dir_all(root.join(SCRATCH_DIR)).unwrap();
        std::fs::write(root.join(STATE_FILE), r#"{"enabled": true}"#).unwrap();
        let voice = Local::with_manifest(root.clone(), None, Manifest::pinned(), Some(Platform::LinuxX64));
        // On, with nothing on the disk and no download running: it says so rather than "ready".
        assert_eq!(voice.status().state, State::Failed);
        assert!(!root.join(SCRATCH_DIR).exists(), "recordings a crash left are deleted");

        // A computer Cedar installs nothing on, unless its owner names a program.
        assert_eq!(Local::with_manifest(root.clone(), None, Manifest::pinned(), None).status().state, State::Unsupported);
        let own = Local::with_manifest(root.clone(), Some("/usr/local/bin/speech".into()), Manifest::pinned(), None);
        let status = own.status();
        assert_eq!((status.state, status.custom, status.installed), (State::Ready, true, true));
        let _ = std::fs::remove_dir_all(root);
    }
}
