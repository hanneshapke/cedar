//! What the setup page may ask the app to do. Nothing here hands the page a server key.

use crate::app::{self, AppState, Status};
use crate::i18n::{self, t};
use crate::models;
use tauri::{AppHandle, Manager, State};

fn fail(e: anyhow::Error) -> String {
    format!("{e:#}")
}

#[tauri::command]
pub fn get_status(state: State<'_, AppState>) -> Status {
    state.status()
}

/// Runs the launch sequence again, after Docker was started or a pull failed.
#[tauri::command]
pub fn recheck(app: AppHandle) {
    tauri::async_runtime::spawn(app::bootstrap(app));
}

/// Sets Docker up: WSL 2 and Docker Desktop on Windows, Docker Desktop on a Mac. The page follows
/// along in `docker_setup`.
#[tauri::command]
pub fn install_docker(app: AppHandle) -> Result<(), String> {
    #[cfg(any(windows, target_os = "macos"))]
    {
        if !app.state::<AppState>().begin_docker_setup() {
            return Err(t("cmd.docker_busy"));
        }
        #[cfg(windows)]
        tauri::async_runtime::spawn(crate::winsetup::install(app));
        #[cfg(target_os = "macos")]
        tauri::async_runtime::spawn(crate::macsetup::install(app));
        Ok(())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = app;
        Err("Cedar sets Docker up only on Windows and macOS".into())
    }
}

/// Installs Tailscale (Windows and macOS); the page follows along in `tailscale_setup`.
#[tauri::command]
pub fn install_tailscale(app: AppHandle) -> Result<(), String> {
    #[cfg(any(windows, target_os = "macos"))]
    {
        if !app.state::<AppState>().begin_tailscale_setup() {
            return Err(t("cmd.tailscale_busy"));
        }
        tauri::async_runtime::spawn(crate::tssetup::install(app));
        Ok(())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = app;
        Err("Cedar installs Tailscale only on Windows and macOS".into())
    }
}

/// Restarts the PC or signs out to finish the Docker setup, and only when it asks for that.
#[tauri::command]
pub fn finish_docker_setup(state: State<'_, AppState>) -> Result<(), String> {
    let sign_out = match state.docker_setup() {
        app::SetupStatus::NeedsSignOut => true,
        app::SetupStatus::NeedsRestart => false,
        _ => return Err(t("cmd.no_restart")),
    };
    #[cfg(windows)]
    return crate::winsetup::restart(sign_out).map_err(fail);
    #[cfg(not(windows))]
    {
        let _ = sign_out;
        Err("only on Windows".into())
    }
}

#[tauri::command]
pub async fn list_models(base_url: String, api_key: String) -> Result<Vec<String>, String> {
    models::list_models(&base_url, &api_key).await.map_err(fail)
}

/// Saves the model server and registers it with cedar (starting the servers first if needed).
/// `source` is `own` or `hosted`, for the page to show which of its options is in use.
#[tauri::command]
pub fn save_model_server(
    app: AppHandle,
    base_url: String,
    api_key: String,
    model: String,
    source: String,
) -> Result<(), String> {
    let base_url = models::normalize_base_url(&base_url).map_err(fail)?;
    // Which of the page's forms it came from: a server of the user's own, or a hosted provider.
    let source = match source.as_str() {
        models::SOURCE_HOSTED => models::SOURCE_HOSTED,
        _ => models::SOURCE_OWN,
    };
    let state = app.state::<AppState>();
    app::refuse_when_remote(&state.config()).map_err(fail)?;
    let model = model.trim().to_string();
    if model.is_empty() {
        return Err(t("cmd.pick_model"));
    }
    state
        .update_config(|c| {
            c.model_source = source.to_string();
            c.llm_base_url = base_url;
            c.llm_api_key = api_key.trim().to_string();
            c.llm_model = model;
        })
        .map_err(fail)?;
    // The one just saved is the one new chats use; a model the app runs with llama.cpp stays.
    state.choose(app::Chosen::Server);
    tauri::async_runtime::spawn(app::apply_model_server(app));
    Ok(())
}

/// Installs llama.cpp and the model that suits this computer's GPU, and makes it the model
/// server. The page follows along in `llama.setup`.
#[tauri::command]
pub fn install_llama(app: AppHandle) -> Result<(), String> {
    if !app.state::<AppState>().begin_llama_setup() {
        return Err(t("cmd.llama_busy"));
    }
    tauri::async_runtime::spawn(crate::llamasetup::install(app));
    Ok(())
}

/// The setup page's "Allow experimental models": what the page offers to run may then be one of
/// the experimental models. `model` is the one picked where several fit (its id in cedar-llama's
/// catalog); without it the pick stays as it was. Only the offer changes; a model that is
/// installed stays until it is removed.
#[tauri::command]
pub fn set_llama_experimental(app: AppHandle, allow: bool, model: Option<String>) -> Result<(), String> {
    use cedar_llama::catalog;
    if let Some(id) = &model {
        if !catalog::by_id(id).is_some_and(|m| m.experimental) {
            return Err(format!("{id} is not an experimental model"));
        }
    }
    let state = app.state::<AppState>();
    // Not under a download, which would go on with the model it started with.
    if state.llama_setup_running() {
        return Err(t("cmd.llama_busy"));
    }
    state
        .update_config(|c| {
            c.llama_experimental = allow;
            if let Some(id) = model {
                c.llama_experimental_model = id;
            }
        })
        .map_err(fail)?;
    crate::window::push_llama(&app);
    Ok(())
}

/// Stops the download; "Set up for me" continues it later.
#[tauri::command]
pub fn cancel_llama(state: State<'_, AppState>) {
    state.cancel_llama();
}

/// Stops llama.cpp and deletes it and its model.
#[tauri::command]
pub async fn remove_llama(app: AppHandle) -> Result<(), String> {
    crate::llamasetup::remove(app).await.map_err(fail)
}

/// Stops the model the app runs with llama.cpp, which frees the GPU's memory, or starts it again.
#[tauri::command]
pub async fn set_llama_stopped(app: AppHandle, stopped: bool) -> Result<(), String> {
    let state = app.state::<AppState>();
    // Not under a download or an update of llama.cpp, which ends by starting it.
    if state.llama_setup_running() {
        return Err(t("cmd.llama_busy"));
    }
    app::set_llama_stopped(app.clone(), stopped).await.map_err(fail)
}

/// Turns the browser tool on or off; on pulls its image and restarts cedar with `BROWSER=on`.
#[tauri::command]
pub fn set_browser(app: AppHandle, enabled: bool) -> Result<(), String> {
    let state = app.state::<AppState>();
    app::refuse_when_remote(&state.config()).map_err(fail)?;
    state
        .update_config(|c| c.browser = enabled)
        .map_err(fail)?;
    tauri::async_runtime::spawn(app::restart(app));
    Ok(())
}

/// Turns the `computer` tool on or off and restarts cedar. On means this computer itself: the
/// model may look at its screen and use its mouse and keyboard, each time with the user's OK.
#[tauri::command]
pub fn set_computer(app: AppHandle, enabled: bool) -> Result<(), String> {
    let state = app.state::<AppState>();
    app::refuse_when_remote(&state.config()).map_err(fail)?;
    state
        .update_config(|c| c.computer = enabled)
        .map_err(fail)?;
    tauri::async_runtime::spawn(app::restart(app));
    Ok(())
}

/// Shares the chat with the phone apps (iOS, Android) over Tailscale, or stops sharing it.
#[tauri::command]
pub async fn set_share(app: AppHandle, enabled: bool) -> Result<(), String> {
    app::set_share(app, enabled).await.map_err(fail)
}

#[tauri::command]
pub fn copy_share_url(state: State<'_, AppState>) -> Result<(), String> {
    let url = state
        .share_url()
        .ok_or_else(|| t("cmd.not_shared"))?;
    crate::tray::copy_to_clipboard(&url).map_err(fail)
}

/// The QR code the iOS and Android apps scan to connect, as SVG markup. It holds the access token, so the
/// page shows it only when asked.
#[tauri::command]
pub fn share_qr(state: State<'_, AppState>) -> Result<String, String> {
    let url = state
        .share_url()
        .ok_or_else(|| t("cmd.not_shared"))?;
    let link = cedar_pairing::connect::link(&url, &state.config().secrets.chat_access_token);
    cedar_pairing::connect::qr_svg(&link).map_err(fail)
}

#[tauri::command]
pub fn open_chat(app: AppHandle) -> Result<(), String> {
    crate::window::show_chat(&app).map_err(fail)
}

#[tauri::command]
pub fn open_in_browser(state: State<'_, AppState>) -> Result<(), String> {
    open::that(state.config().chat_url()).map_err(|e| e.to_string())
}

/// Opens a link from the setup page (Get Docker Desktop, Tailscale, Docker's terms) in the default browser: the
/// web view doesn't follow `target="_blank"` links itself (on Windows, WebView2 drops them).
#[tauri::command]
pub fn open_url(url: String) -> Result<(), String> {
    let parsed = url::Url::parse(&url).map_err(|e| e.to_string())?;
    crate::window::open_web_link(&parsed).map_err(fail)
}

#[tauri::command]
pub fn open_logs(state: State<'_, AppState>) -> Result<(), String> {
    open::that(&state.paths.logs).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn copy_token(state: State<'_, AppState>) -> Result<(), String> {
    crate::tray::copy_to_clipboard(state.config().chat_token()).map_err(fail)
}

/// Uses the chat server on another computer that `link` (the `cedar://connect` link its Phone
/// settings or setup page shows) or `server` and `token` name, once it answers; the app then
/// restarts into it. An error says why it can't, with nothing changed.
#[tauri::command]
pub async fn connect_remote(
    app: AppHandle,
    link: String,
    server: String,
    token: String,
) -> Result<(), String> {
    let remote = crate::remote::from_input(&link, &server, &token).map_err(fail)?;
    crate::remote::switch(app, Some(remote)).await.map_err(fail)
}

/// The question's "this computer": the launch sequence starts, or the chat shows if it already
/// runs (see `app::choose_local`).
#[tauri::command]
pub fn choose_local(app: AppHandle) -> Result<(), String> {
    app::choose_local(app).map_err(fail)
}

/// Goes back to running the servers on this computer; the app restarts.
#[tauri::command]
pub async fn disconnect_remote(app: AppHandle) -> Result<(), String> {
    crate::remote::switch(app, None).await.map_err(fail)
}

/// Starts Tailscale on this computer and checks the chat on another computer again, when the
/// page offered that (`remote_tailscale_offer`). The page follows along in `remote`.
#[tauri::command]
pub async fn connect_tailscale(app: AppHandle) -> Result<(), String> {
    app::connect_tailscale(app).await.map_err(fail)
}

/// The page's Unlock, while the chat on another computer is locked: `secret` is its password, or
/// its recovery key (`recovery_key`). Comes back once the chat is open (and shows it), or with
/// why it isn't.
#[tauri::command]
pub async fn unlock_remote(
    app: AppHandle,
    secret: String,
    recovery_key: bool,
) -> Result<(), String> {
    app::unlock_remote(app, secret, recovery_key)
        .await
        .map_err(fail)
}

/// "Check now" on the setup page.
#[tauri::command]
pub async fn check_for_updates(app: AppHandle) -> Result<(), String> {
    crate::update::check(&app, true).await.map_err(fail)
}

/// The banner's Update: downloads and installs the newer release, then restarts into it.
#[tauri::command]
pub fn install_update(app: AppHandle) {
    tauri::async_runtime::spawn(crate::update::install(app));
}

/// Hides the banner until a later release than this one is out.
#[tauri::command]
pub fn dismiss_update(app: AppHandle) -> Result<(), String> {
    crate::update::dismiss(&app).map_err(fail)
}

#[tauri::command]
pub fn set_check_updates(app: AppHandle, enabled: bool) -> Result<(), String> {
    crate::update::set_enabled(&app, enabled).map_err(fail)
}

/// The language picked on the setup page (its first step, or its Language menu): saved, and used
/// from now on for the tray menu and the app's own messages. cedar gets it as `DEFAULT_LOCALE`
/// the next time it starts; a running one isn't restarted for it.
#[tauri::command]
pub fn set_locale(app: AppHandle, locale: String) -> Result<(), String> {
    let tag = i18n::normalize(&locale)
        .ok_or_else(|| i18n::tf("cmd.bad_locale", &[("locale", locale.trim())]))?;
    app.state::<AppState>()
        .update_config(|c| c.locale = tag.to_string())
        .map_err(fail)?;
    i18n::set_locale(tag);
    crate::tray::relabel(&app);
    Ok(())
}
