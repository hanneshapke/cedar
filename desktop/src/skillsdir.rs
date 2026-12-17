//! The chat's Settings → Skills, in the app: choosing the folder cedar reads skills from with the
//! system's folder picker, and showing that folder in Finder or Explorer. A page in a browser has
//! no way to name a folder on this computer, so the page asks the app (see `window::page_action`),
//! the app saves the choice with cedar (`skills_dir` in `PUT /v1/admin/settings`), which applies it
//! to the next run without a restart, and the page hears back through `cedarSkills.fromApp`.
//!
//! With no folder yet, the page suggests one (`~/.cedar/skills`, see `paths::suggested_skills`)
//! that the app makes and saves in one step.
//!
//! Only for the servers this app runs: a chat on another computer has its own folders, which a
//! picker here can't name.

use crate::app::AppState;
use crate::i18n::t;
use crate::window;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;

/// Shows the folder picker, starting at the folder in use, else the suggested one (once it
/// exists), and saves the folder picked.
pub fn choose(app: &AppHandle) {
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let current = current_dir(&handle).await.ok().flatten();
        let suggested = handle.state::<AppState>().paths.skills.clone();
        let mut dialog = handle.dialog().file().set_title(t("skills.choose_title"));
        if let Some(dir) = current.into_iter().chain([suggested]).find(|d| d.is_dir()) {
            dialog = dialog.set_directory(dir);
        }
        if let Ok(win) = window::main_window(&handle) {
            dialog = dialog.set_parent(&win);
        }
        let app = handle.clone();
        dialog.pick_folder(move |picked| {
            let Some(picked) = picked else {
                tell(&app, json!({ "cancelled": true }));
                return;
            };
            tauri::async_runtime::spawn(async move {
                let answer = match picked.into_path() {
                    Ok(dir) => match save(&app, &dir).await {
                        Ok(dir) => json!({ "dir": dir }),
                        Err(e) => json!({ "error": format!("{e:#}") }),
                    },
                    Err(e) => json!({ "error": e.to_string() }),
                };
                tell(&app, answer);
            });
        });
    });
}

/// Makes the suggested folder, if it isn't there, and saves it as the skills folder.
pub fn use_suggested(app: &AppHandle) {
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let dir = handle.state::<AppState>().paths.skills.clone();
        let answer = match make_and_save(&handle, &dir).await {
            Ok(dir) => json!({ "dir": dir }),
            Err(e) => json!({ "error": format!("{e:#}") }),
        };
        tell(&handle, answer);
    });
}

async fn make_and_save(app: &AppHandle, dir: &Path) -> Result<String> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    save(app, dir).await
}

/// Opens the folder in use in Finder or Explorer. The path comes from cedar (or is the app's
/// suggestion), not from the page, and only a folder is opened.
///
/// With no folder chosen yet it opens the suggested one, made if it isn't there, without choosing
/// it: somewhere to put skills before *Use suggested folder*.
pub fn show(app: &AppHandle) {
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let suggested = handle.state::<AppState>().paths.skills.clone();
        let result = match current_dir(&handle).await {
            Ok(Some(dir)) if dir.is_dir() => open::that(&dir).context("opening the folder"),
            Ok(Some(dir)) => Err(anyhow::anyhow!("{} is not there any more", dir.display())),
            Ok(None) => std::fs::create_dir_all(&suggested)
                .with_context(|| format!("creating {}", suggested.display()))
                .and_then(|()| open::that(&suggested).context("opening the folder")),
            Err(e) => Err(e),
        };
        if let Err(e) = result {
            tell(&handle, json!({ "error": format!("{e:#}") }));
        }
    });
}

/// Tells the chat page, once it has loaded, that it may offer the folder picker, and which folder
/// to suggest: only while the app runs the servers here.
pub fn push(app: &AppHandle) {
    let state = app.state::<AppState>();
    if state.config().remote_server().is_some() {
        return;
    }
    let Ok(win) = window::main_window(app) else {
        return;
    };
    let chat = state.config().chat_url();
    if !win.url().is_ok_and(|u| u.origin().ascii_serialization() == chat) {
        return;
    }
    let hello = json!({ "suggested": state.paths.skills.to_string_lossy() });
    let _ = win.eval(format!(
        "window.__CEDAR_APP_SKILLS__ = {hello}; window.dispatchEvent(new Event('cedar-app-skills'));"
    ));
}

/// Hands the page what came of a request: `{dir}` (saved), `{error}`, or `{cancelled}`.
fn tell(app: &AppHandle, answer: Value) {
    let Ok(win) = window::main_window(app) else {
        return;
    };
    let _ = win.eval(format!(
        "if (typeof cedarSkills !== 'undefined') cedarSkills.fromApp({answer});"
    ));
}

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder().timeout(Duration::from_secs(15)).build()?)
}

/// The folder cedar reads skills from: the one chosen, else `SKILLS_DIR`.
async fn current_dir(app: &AppHandle) -> Result<Option<PathBuf>> {
    let cfg = app.state::<AppState>().config();
    let resp = client()?
        .get(format!("{}/v1/admin/settings", cfg.cedar_url()))
        .bearer_auth(&cfg.secrets.cedar_api_key)
        .send()
        .await
        .context("could not reach cedar")?;
    let settings: Value = resp.error_for_status()?.json().await?;
    Ok(folder_of(&settings))
}

/// The folder in use, as `GET /v1/admin/settings` says: the chosen one, else the default.
fn folder_of(settings: &Value) -> Option<PathBuf> {
    settings["skills_dir"]
        .as_str()
        .or_else(|| settings["defaults"]["skills_dir"].as_str())
        .filter(|d| !d.trim().is_empty())
        .map(PathBuf::from)
}

/// Has cedar read skills from `dir` from now on. Returns the folder as cedar saved it.
async fn save(app: &AppHandle, dir: &Path) -> Result<String> {
    let cfg = app.state::<AppState>().config();
    let resp = client()?
        .put(format!("{}/v1/admin/settings", cfg.cedar_url()))
        .bearer_auth(&cfg.secrets.cedar_api_key)
        .json(&json!({ "skills_dir": dir.to_string_lossy() }))
        .send()
        .await
        .context("could not reach cedar")?;
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        let message = body["error"]["message"].as_str().unwrap_or("").to_string();
        bail!("cedar did not take the folder ({status}): {message}");
    }
    Ok(body["skills_dir"].as_str().unwrap_or_default().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_suggested_folder_is_beside_the_personal_tools() {
        let home = Path::new("/Users/me");
        assert_eq!(crate::paths::suggested_skills(home), PathBuf::from("/Users/me/.cedar/skills"));
    }

    #[test]
    fn the_folder_in_use_is_the_chosen_one_else_the_default() {
        let both = json!({ "skills_dir": "/chosen", "defaults": { "skills_dir": "/env" } });
        assert_eq!(folder_of(&both), Some(PathBuf::from("/chosen")));
        let default = json!({ "skills_dir": null, "defaults": { "skills_dir": "/env" } });
        assert_eq!(folder_of(&default), Some(PathBuf::from("/env")));
        let none = json!({ "skills_dir": null, "defaults": { "skills_dir": null } });
        assert_eq!(folder_of(&none), None);
    }
}
