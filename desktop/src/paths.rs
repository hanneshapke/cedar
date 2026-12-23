//! Where the app keeps its files. Tauri derives both directories from the bundle identifier:
//! `~/Library/Application Support/io.github.hanneshapke.cedar/` and `~/Library/Logs/io.github.hanneshapke.cedar/`.
//! Personal tools live in `~/.cedar/tools`, where people put their own and where tools installed
//! from the registry go.

use anyhow::{Context, Result};
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

#[derive(Clone, Debug)]
pub struct Paths {
    /// Config and the two SQLite databases.
    pub data: PathBuf,
    /// `cedar.log` and `cedar-chat.log`.
    pub logs: PathBuf,
    /// Personal tools (cedar's `TOOLS_DIR`): `~/.cedar/tools`.
    pub tools: PathBuf,
    /// The folder Settings → Skills suggests for skills, made only once chosen: see
    /// [`suggested_skills`].
    pub skills: PathBuf,
}

/// Where Settings → Skills suggests keeping skills: `~/.cedar/skills` (`%USERPROFILE%\.cedar\skills`
/// on Windows), beside the personal tools and where the README's layout has them. Not Documents:
/// on a Mac that folder is behind a privacy prompt that cedar, running in the background, can't
/// answer, and both there and on Windows it is often synced to iCloud or OneDrive, which may keep
/// only a placeholder of a file on this computer. Not the app's own data folder either, which
/// people don't look in.
pub fn suggested_skills(home: &std::path::Path) -> PathBuf {
    home.join(".cedar").join("skills")
}

impl Paths {
    pub fn resolve(app: &AppHandle) -> Result<Self> {
        let data = app.path().app_data_dir().context("no application support directory")?;
        let logs = app.path().app_log_dir().context("no logs directory")?;
        std::fs::create_dir_all(&data).with_context(|| format!("creating {}", data.display()))?;
        std::fs::create_dir_all(&logs).with_context(|| format!("creating {}", logs.display()))?;
        let home = app.path().home_dir().context("no home directory")?;
        let tools = home.join(".cedar").join("tools");
        std::fs::create_dir_all(&tools).with_context(|| format!("creating {}", tools.display()))?;
        let skills = suggested_skills(&home);
        Ok(Self { data, logs, tools, skills })
    }

    pub fn config(&self) -> PathBuf {
        self.data.join("config.json")
    }

    pub fn cedar_db(&self) -> PathBuf {
        self.data.join("cedar.db")
    }

    pub fn chat_db(&self) -> PathBuf {
        self.data.join("cedar-chat.db")
    }

    pub fn cedar_log(&self) -> PathBuf {
        self.logs.join("cedar.log")
    }

    pub fn chat_log(&self) -> PathBuf {
        self.logs.join("cedar-chat.log")
    }

    /// The llama.cpp builds the app installed (see llamasetup.rs).
    pub fn llama(&self) -> PathBuf {
        self.data.join("llama")
    }

    /// The models downloaded for it.
    pub fn models(&self) -> PathBuf {
        self.data.join("models")
    }

    pub fn llama_log(&self) -> PathBuf {
        self.logs.join("llama-server.log")
    }

    /// The process id of the llama-server the app started, to find one a crash left behind.
    pub fn llama_pid(&self) -> PathBuf {
        self.data.join("llama-server.pid")
    }
}
