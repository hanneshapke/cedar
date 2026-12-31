//! The one window: the setup page the app serves itself, or the chat served by cedar-chat (the
//! app's own, or one on another computer, see remote.rs).

use crate::app::AppState;
use crate::config::Config;
use anyhow::{anyhow, Context, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::webview::{DownloadEvent, NewWindowResponse, PageLoadEvent};
use tauri::{AppHandle, Manager, Runtime, Webview, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use url::Url;

pub const MAIN: &str = "main";

/// Where the chat's pages send the window to ask the app for something: the update banner's
/// Update and Dismiss (update.js), the Phone page's button that turns sharing with the phone
/// apps on (pairing.js), Settings' "Connect Google", whose sign-in page opens in the default
/// browser (settings.js), the Actions page's screen recorder (actions.js, see recorder.rs),
/// Settings → Skills' folder picker (skills.js, see skillsdir.rs), the steps of "Show me how"
/// (guide.js, see guide.rs), a page's word that it can be told of a summons (summon.js), and the
/// shortcut's setting (summon-settings.js; see shortcut.rs for both).
/// Never loaded, the window catches it (see [`create`]). The chat page has
/// no other way to reach the app.
const APP_PATH: &str = "/__cedar-app/";

/// Keeps a link or a file dropped on the window from taking the place of the page in it.
/// A script rather than a rule in [`page_action`], which can't tell a dropped link from a
/// sign-in page the chat itself sends the window to (mcp.js).
const DROPS_SCRIPT: &str = include_str!("drops.js");

/// The setup page's own URL, where Tauri serves `ui/index.html`: `tauri://localhost` on a Mac,
/// `http://tauri.localhost` on Windows. Not read back from the window after it is built: on
/// Windows that is still `about:blank` until WebView2 commits its first navigation, and going
/// back there from the tray left the window blank.
fn setup_url() -> Url {
    let url = if cfg!(windows) {
        "http://tauri.localhost/index.html"
    } else {
        "tauri://localhost/index.html"
    };
    Url::parse(url).expect("the setup page's URL is valid")
}

pub fn create(app: &AppHandle, cfg: &Config) -> Result<WebviewWindow> {
    let chat = cfg.chat_url();
    let remote = cfg.remote_server().is_some();
    // Steps are shown on this computer's screen, so only for the cedar that runs on it.
    let guide = crate::guide::available() && !remote;
    let script = token_script(&chat, cfg.chat_token(), cfg.chat_admin_token(), guide);
    let handle = app.clone();
    let win = WebviewWindowBuilder::new(app, MAIN, WebviewUrl::App("index.html".into()))
        .title("Cedar")
        .inner_size(1120.0, 780.0)
        .min_inner_size(720.0, 520.0)
        // The page follows a guide run while this window is out of the way (see guide.rs).
        .background_throttling(tauri::utils::config::BackgroundThrottlingPolicy::Disabled)
        .initialization_script(script)
        // The chat takes files dropped on its message box (see attach.js), but Tauri's own handler
        // answers every drop, so none would reach the page. The web view goes to a link or a file
        // the page doesn't take; DROPS_SCRIPT stops that, and [`page_action`] any file it misses.
        .disable_drag_drop_handler()
        .initialization_script_for_all_frames(DROPS_SCRIPT)
        .on_new_window(|url, _| {
            if let Err(e) = open_web_link(&url) {
                eprintln!("opening {url}: {e:#}");
            }
            NewWindowResponse::Deny
        })
        .on_navigation(move |url| match page_action(url, &chat, remote) {
            Some(PageAction::OpenInBrowser(target)) => {
                if let Err(e) = open_web_link(&target) {
                    eprintln!("opening {target}: {e:#}");
                }
                false
            }
            Some(action) => {
                run_page_action(&handle, action);
                false
            }
            None => true,
        })
        .on_download({
            // Where each download in progress is going, by its URL: on a Mac the web view doesn't
            // say once it is done.
            let saving = Mutex::new(HashMap::<Url, PathBuf>::new());
            move |webview, event| {
                match event {
                    DownloadEvent::Requested { url, destination } => {
                        if let Ok(mut saving) = saving.lock() {
                            saving.insert(url, destination.clone());
                        }
                    }
                    DownloadEvent::Finished { url, path, success } => {
                        let wanted = saving.lock().ok().and_then(|mut saving| saving.remove(&url));
                        if let Some(saved) = path.or(wanted) {
                            tell_downloaded(&webview, &saved, success);
                        }
                    }
                    _ => {}
                }
                true // saved where the web view would anyway: the Downloads folder
            }
        })
        .on_page_load(|webview, payload| match payload.event() {
            PageLoadEvent::Started => crate::shortcut::page_loads(webview.app_handle()),
            PageLoadEvent::Finished => {
                let status = webview.app_handle().state::<AppState>().update();
                push_update(webview.app_handle(), &status);
                push_llama(webview.app_handle());
                crate::skillsdir::push(webview.app_handle());
            }
        })
        .build()
        .context("creating the window")?;
    crate::front::move_to_shown_desktop(&win)?;
    Ok(win)
}

/// Opens a link in the default browser. The window never opens a second one: a link the chat
/// opens in a new tab (`target="_blank"`, `window.open`), such as a source in an answer's
/// references, goes here instead; the web view drops such links on its own (WKWebView on a Mac
/// opens nothing). Only http(s) URLs, so a page can't have the app open a file or run a program.
pub fn open_web_link(url: &Url) -> Result<()> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(anyhow!("not a web link: {url}"));
    }
    open::that(url.as_str()).context("opening the default browser")
}

/// Tells the chat page that a download it started is done, so it can say so: the web view saves
/// the file to the Downloads folder (a number added when the name is taken) and shows nothing.
/// Only the file's name and its folder's name go to the page, never the rest of the path.
fn tell_downloaded<R: Runtime>(webview: &Webview<R>, saved: &Path, ok: bool) {
    let Some(name) = saved.file_name() else {
        return;
    };
    let folder = saved.parent().and_then(Path::file_name).map(|f| f.to_string_lossy().into_owned());
    let message = serde_json::json!({
        "name": name.to_string_lossy(),
        "folder": folder.unwrap_or_default(),
        "ok": ok,
    });
    // `cedarDownloaded` is a top-level function of the chat's app.js.
    let _ = webview.eval(format!(
        "if (typeof cedarDownloaded === 'function') cedarDownloaded({message});"
    ));
}

/// Runs before every page the window loads. On the chat's own origin it hands the page the access
/// token the server expects (so there is no token prompt) and the admin token its Settings page
/// sends with changes to cedar's models and integrations, and tells it that it runs in the app
/// (whose web view can't take browser push; it offers desktop notifications instead); anywhere
/// else it does nothing. Without an admin token (a chat on another computer) the page keeps the
/// one its Settings asked for. Where the app can record the screen for the page (see
/// recorder.rs) it says that too, since the page can't find it out, and likewise where it can
/// keep the passphrase of memory exports in the Keychain (see keychain.rs), and where it has a
/// shortcut to summon it (see shortcut.rs).
fn token_script(chat_url: &str, token: &str, admin_token: &str, guide: bool) -> String {
    let origin = serde_json::to_string(chat_url).unwrap_or_default();
    let token = serde_json::to_string(token).unwrap_or_default();
    let admin = if admin_token.is_empty() {
        String::new()
    } else {
        let admin = serde_json::to_string(admin_token).unwrap_or_default();
        format!("window.sessionStorage.setItem('cedar-chat-admin', {admin});\n      ")
    };
    let recorder = if crate::recorder::Recorder::available() {
        "\n      window.__CEDAR_DESKTOP_RECORDER__ = true;"
    } else {
        ""
    };
    let keychain = if crate::keychain::available() {
        "\n      window.__CEDAR_DESKTOP_KEYCHAIN__ = true;"
    } else {
        ""
    };
    let summon = if crate::shortcut::available() {
        "\n      window.__CEDAR_DESKTOP_SUMMON__ = true;"
    } else {
        ""
    };
    let guide = if guide { "\n      window.__CEDAR_DESKTOP_GUIDE__ = true;" } else { "" };
    format!(
        "(function () {{\n  try {{\n    if (window.location.origin === {origin}) {{\n      \
         window.localStorage.setItem('cedar-chat-token', {token});\n      \
         {admin}window.__CEDAR_DESKTOP_APP__ = true;{recorder}{keychain}{summon}{guide}\n    }}\n  }} catch (e) {{}}\n}})();"
    )
}

/// What a chat page may ask the app for, by sending the window to [`APP_PATH`].
#[derive(Debug, PartialEq)]
enum PageAction {
    /// The update banner's Update.
    Install,
    /// Settings' "Run a model here with llama.cpp", and "Manage…" on the model the app runs: the
    /// setup page, with that option open.
    SetupModel,
    /// The update banner's Dismiss.
    Dismiss,
    /// The Phone page's "Turn on sharing".
    ShareOn,
    /// A page to show in the default browser rather than in the window: Google's sign-in for
    /// "Connect Google", which a web view can't do every way of (passkeys, Sign in with Apple).
    /// Only https.
    OpenInBrowser(Url),
    /// The Actions page's recorder: say which displays there are.
    RecordDisplays,
    /// Record a display (of that number, or the main one), for at most so many seconds.
    RecordStart(Option<u64>, Option<u32>),
    /// Stop recording and hand the recording to the page.
    RecordStop,
    /// Stop recording, or forget the finished recording, without handing anything over.
    RecordCancel,
    /// The Memory page's export and import: hand over the passphrase kept in the Keychain,
    /// after Touch ID (see keychain.rs).
    PassphraseGet,
    /// Say whether one is kept.
    PassphraseHas,
    /// Keep this passphrase in the Keychain.
    PassphraseSave(String),
    /// Keep none.
    PassphraseForget,
    /// Settings → Skills' "Choose folder…": the folder picker, for the folder cedar reads skills from.
    SkillsChoose,
    /// Settings → Skills' "Open folder": the folder in use (else the suggested one), in Finder or
    /// Explorer.
    SkillsShow,
    /// Settings → Skills' "Use suggested folder": make `~/.cedar/skills` and use it.
    SkillsSuggested,
    /// "Show me how" (see guide.rs): the user allowed Cedar to look, so step aside and show the
    /// panel, with these words on it.
    /// The display to show them on, when the user chose another than the main one.
    GuideStart(serde_json::Value, Option<u32>),
    /// Say which displays there are, for the user to choose where to be shown.
    GuideDisplays,
    /// Show this step: its mark on the screen, its words in the panel.
    GuideShow(serde_json::Value),
    /// The step was answered: clear the mark while Cedar looks again.
    GuideWait,
    /// The response is over: take the guide down and bring the window back.
    GuideEnd,
    /// The page can be told of a summons from now on, and is, if one is still waiting for it.
    SummonReady,
    /// Settings → Shortcut is on display from now on, or no longer.
    ShortcutSetting(bool),
    /// Its switch: the shortcut summons Cedar, or nothing does.
    ShortcutTurn(bool),
    /// These keys, pressed there, are to be the shortcut; `true`: though they have another use.
    ShortcutKeys(String, bool),
    /// A request caught but not acted on.
    Ignore,
}

/// The page's request, when `url` is the chat's address for one. A chat on another computer
/// (`remote`) can't turn on sharing this computer's chat, which isn't running; it is caught all
/// the same, so the window doesn't load the path from that server. So is a file: the web view goes
/// to one that is dropped beside the message box, and it would take the place of the chat.
fn page_action(url: &Url, chat: &str, remote: bool) -> Option<PageAction> {
    if url.scheme() == "file" {
        return Some(PageAction::Ignore);
    }
    if url.origin().ascii_serialization() != chat {
        return None;
    }
    match url.path().strip_prefix(APP_PATH)? {
        "update/install" => Some(PageAction::Install),
        "update/dismiss" => Some(PageAction::Dismiss),
        // With the chat on another computer there is no model to run here.
        "setup/model" if remote => Some(PageAction::Ignore),
        "setup/model" => Some(PageAction::SetupModel),
        "share/on" if remote => Some(PageAction::Ignore),
        "share/on" => Some(PageAction::ShareOn),
        // The folders of another computer can't be picked here.
        "skills/choose" | "skills/show" | "skills/suggested" if remote => Some(PageAction::Ignore),
        "skills/choose" => Some(PageAction::SkillsChoose),
        "skills/show" => Some(PageAction::SkillsShow),
        "skills/suggested" => Some(PageAction::SkillsSuggested),
        // This computer's screen, whichever computer the chat is on.
        "record/displays" => Some(PageAction::RecordDisplays),
        "record/start" => Some(PageAction::RecordStart(
            url.query_pairs().find(|(k, _)| k == "max").and_then(|(_, v)| v.parse().ok()),
            url.query_pairs().find(|(k, _)| k == "display").and_then(|(_, v)| v.parse().ok()),
        )),
        "record/stop" => Some(PageAction::RecordStop),
        "record/cancel" => Some(PageAction::RecordCancel),
        // Kept per chat address, so whichever computer the chat is on; nowhere but on a Mac.
        "passphrase/has" | "passphrase/get" | "passphrase/save" | "passphrase/forget" if !crate::keychain::available() => Some(PageAction::Ignore),
        "passphrase/has" => Some(PageAction::PassphraseHas),
        "passphrase/get" => Some(PageAction::PassphraseGet),
        "passphrase/save" => Some(
            url.query_pairs()
                .find(|(k, _)| k == "value")
                .map_or(PageAction::Ignore, |(_, v)| PageAction::PassphraseSave(v.into_owned())),
        ),
        "passphrase/forget" => Some(PageAction::PassphraseForget),
        // This computer's screen, and only the cedar that runs on it can see it.
        "guide/start" | "guide/show" | "guide/wait" | "guide/end" | "guide/displays" if remote || !crate::guide::available() => {
            Some(PageAction::Ignore)
        }
        "guide/start" => {
            let display = url.query_pairs().find(|(k, _)| k == "display").and_then(|(_, v)| v.parse().ok());
            Some(json_query(url, "labels").map_or(PageAction::Ignore, |labels| PageAction::GuideStart(labels, display)))
        }
        "guide/displays" => Some(PageAction::GuideDisplays),
        "guide/show" => Some(json_query(url, "step").map_or(PageAction::Ignore, PageAction::GuideShow)),
        "guide/wait" => Some(PageAction::GuideWait),
        "guide/end" => Some(PageAction::GuideEnd),
        // The shortcut brings the window up whichever computer the chat is on, where the app has one.
        "summon/ready" | "shortcut/show" | "shortcut/hide" | "shortcut/on" | "shortcut/off" | "shortcut/keys"
            if !crate::shortcut::available() =>
        {
            Some(PageAction::Ignore)
        }
        "summon/ready" => Some(PageAction::SummonReady),
        "shortcut/show" => Some(PageAction::ShortcutSetting(true)),
        "shortcut/hide" => Some(PageAction::ShortcutSetting(false)),
        "shortcut/on" => Some(PageAction::ShortcutTurn(true)),
        "shortcut/off" => Some(PageAction::ShortcutTurn(false)),
        "shortcut/keys" => {
            let anyway = url.query_pairs().any(|(k, v)| k == "anyway" && v == "1");
            Some(
                url.query_pairs()
                    .find(|(k, _)| k == "value")
                    .map_or(PageAction::Ignore, |(_, v)| PageAction::ShortcutKeys(v.into_owned(), anyway)),
            )
        }
        "open" => url
            .query_pairs()
            .find(|(k, _)| k == "url")
            .and_then(|(_, v)| Url::parse(&v).ok())
            .filter(|target| target.scheme() == "https")
            .map(PageAction::OpenInBrowser),
        _ => None,
    }
}

/// A JSON object the page sent as the query parameter `name`.
fn json_query(url: &Url, name: &str) -> Option<serde_json::Value> {
    let (_, value) = url.query_pairs().find(|(k, _)| k == name)?;
    serde_json::from_str::<serde_json::Value>(&value).ok().filter(|v| v.is_object())
}

fn run_page_action(app: &AppHandle, action: PageAction) {
    match action {
        // Only does something while a newer release is known; it is the genuine, signed one.
        PageAction::Install => {
            tauri::async_runtime::spawn(crate::update::install(app.clone()));
        }
        PageAction::Dismiss => {
            if let Err(e) = crate::update::dismiss(app) {
                eprintln!("dismissing the update: {e:#}");
            }
        }
        PageAction::SetupModel => {
            if let Err(e) = show_model_setup(app) {
                eprintln!("showing the setup page: {e:#}");
            }
        }
        // The same as ticking the switch on the setup page; the page says what happened.
        PageAction::ShareOn => {
            tauri::async_runtime::spawn(crate::app::share_from_chat(app.clone()));
        }
        PageAction::SkillsChoose => crate::skillsdir::choose(app),
        PageAction::SkillsShow => crate::skillsdir::show(app),
        PageAction::SkillsSuggested => crate::skillsdir::use_suggested(app),
        PageAction::RecordDisplays => crate::recorder::displays(app),
        PageAction::RecordStart(max_secs, display) => crate::recorder::start(app, max_secs, display),
        PageAction::RecordStop => crate::recorder::stop(app),
        PageAction::RecordCancel => crate::recorder::cancel(app),
        PageAction::PassphraseHas => crate::keychain::has(app, chat_origin(app)),
        PageAction::PassphraseGet => crate::keychain::get(app, chat_origin(app)),
        PageAction::PassphraseSave(passphrase) => crate::keychain::save(app, chat_origin(app), passphrase),
        PageAction::PassphraseForget => crate::keychain::forget(app, chat_origin(app)),
        PageAction::GuideStart(labels, display) => crate::guide::start(app, labels, display),
        PageAction::GuideDisplays => crate::guide::displays(app),
        PageAction::GuideShow(step) => crate::guide::show(app, step),
        PageAction::GuideWait => crate::guide::wait(app),
        PageAction::GuideEnd => crate::guide::end(app),
        PageAction::SummonReady => crate::shortcut::page_ready(app),
        PageAction::ShortcutSetting(shown) => crate::shortcut::setting(app, shown),
        PageAction::ShortcutTurn(on) => crate::shortcut::turn(app, on),
        PageAction::ShortcutKeys(keys, anyway) => crate::shortcut::change(app, &keys, anyway),
        // Handled in `create`, which needs no app handle for it.
        PageAction::OpenInBrowser(_) => {}
        PageAction::Ignore => {}
    }
}

/// The address of the chat the window shows, which a kept passphrase belongs to.
fn chat_origin(app: &AppHandle) -> String {
    app.state::<AppState>().config().chat_url()
}

/// Tells the chat's Settings whether the app can run a model with llama.cpp, or already does (see
/// `AppState::llama_for_chat`), when the window shows the chat and whenever that changes. The page
/// reads `window.__CEDAR_LLAMA__` when it offers to add a model.
pub fn push_llama(app: &AppHandle) {
    let Ok(win) = main_window(app) else {
        return;
    };
    let state = app.state::<AppState>();
    let chat = state.config().chat_url();
    let on_chat = win.url().map(|u| u.origin().ascii_serialization() == chat).unwrap_or(false);
    if !on_chat {
        return;
    }
    let json = state.llama_for_chat();
    let _ = win.eval(format!(
        "window.__CEDAR_LLAMA__ = {json}; window.dispatchEvent(new Event('cedar-llama'));"
    ));
}

/// The setup page with its llama.cpp option open (the page reads the `#llama` it is sent to).
pub fn show_model_setup(app: &AppHandle) -> Result<()> {
    let win = main_window(app)?;
    let mut setup = setup_url();
    setup.set_fragment(Some("llama"));
    win.navigate(setup)?;
    present(&win)
}

/// Tells the chat page's banner what the updater knows, when the window shows the chat. The
/// setup page asks for it itself (`get_status`).
pub fn push_update(app: &AppHandle, status: &crate::update::UpdateStatus) {
    let Ok(win) = main_window(app) else {
        return;
    };
    let chat = app.state::<AppState>().config().chat_url();
    let on_chat = win
        .url()
        .map(|u| u.origin().ascii_serialization() == chat)
        .unwrap_or(false);
    if !on_chat {
        return;
    }
    let json = crate::update::for_chat(status).to_string();
    // `cedarUpdate` is a top-level `const` of update.js, not a property of window.
    let _ = win.eval(format!(
        "if (typeof cedarUpdate !== 'undefined') cedarUpdate.fromApp({json});"
    ));
}

pub(crate) fn main_window(app: &AppHandle) -> Result<WebviewWindow> {
    app.get_webview_window(MAIN)
        .ok_or_else(|| anyhow!("the main window is gone"))
}

/// Shows the window and brings it forward. While the window is up the app is a regular one, with
/// a Dock icon and a Command-Tab entry (a taskbar button on Windows); closing it (see main.rs)
/// makes it a menu bar (tray) app again.
pub fn present(win: &WebviewWindow) -> Result<()> {
    crate::front::stay();
    #[cfg(target_os = "macos")]
    win.app_handle()
        .set_activation_policy(tauri::ActivationPolicy::Regular)
        .context("switching to a regular app")?;
    win.show()?;
    win.unminimize()?;
    win.set_focus()?;
    #[cfg(windows)]
    crate::front::to_dialog(win)?;
    Ok(())
}

/// Takes the window out of the way without closing anything, as closing it does (see main.rs):
/// the app is a menu bar app again until [`present`]. For a screen recording, which should show
/// what the person does and not Cedar, and so starts only once the window is gone: this returns
/// when it is hidden (or after a second, should the main thread be busy). Not for the main
/// thread itself, which it would wait on.
pub fn hide_and_wait(app: &AppHandle) {
    let (done, hidden) = std::sync::mpsc::channel();
    let handle = app.clone();
    let asked = app.run_on_main_thread(move || {
        if let Ok(win) = main_window(&handle) {
            let _ = win.hide();
        }
        #[cfg(target_os = "macos")]
        let _ = handle.set_activation_policy(tauri::ActivationPolicy::Accessory);
        let _ = done.send(());
    });
    if asked.is_ok() {
        let _ = hidden.recv_timeout(std::time::Duration::from_secs(1));
    }
}

/// Brings the window up for a summons (see shortcut.rs). As "Open Cedar" does, but without taking
/// the setup page away from someone who began something on it.
pub fn come_forward(app: &AppHandle) -> Result<()> {
    let win = main_window(app)?;
    if !on_setup(&win) || !app.state::<AppState>().chat_ready() {
        return show(app);
    }
    present(&win)?;
    let handle = app.clone();
    // A top-level function of the setup page's app.js. Should it not answer, the page stays.
    win.eval_with_callback("setupBegun()", move |begun| {
        if begun == "false" {
            if let Err(e) = main_window(&handle).and_then(|win| load_chat(&handle, &win)) {
                eprintln!("opening the chat: {e:#}");
            }
        }
    })?;
    Ok(())
}

/// Tells the page that Cedar was summoned. What it does about it is its own affair (summon.js).
pub fn tell_summoned(app: &AppHandle) -> Result<()> {
    Ok(main_window(app)?.eval("window.dispatchEvent(new Event('cedar-summon'));")?)
}

/// Brings the window back as it is, on whatever page it shows.
pub fn reveal(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Err(e) = main_window(&handle).and_then(|win| present(&win)) {
            eprintln!("showing the window: {e:#}");
        }
    });
}

/// Loads the chat (unless it is already open) and brings the window forward.
pub fn show_chat(app: &AppHandle) -> Result<()> {
    let win = main_window(app)?;
    load_chat(app, &win)?;
    present(&win)
}

/// Loads the chat, unless it is already open.
fn load_chat(app: &AppHandle, win: &WebviewWindow) -> Result<()> {
    let chat = app.state::<AppState>().config().chat_url();
    let on_chat = win
        .url()
        .map(|u| u.origin().ascii_serialization() == chat)
        .unwrap_or(false);
    if !on_chat {
        win.navigate(chat_address(&chat, &app.state::<AppState>().config().locale, "")?)?;
    }
    Ok(())
}

/// Opens a conversation in the chat (`None`: just the chat) and brings the window forward. On
/// the chat already, only the hash changes, so the page keeps its state.
pub fn show_conversation(app: &AppHandle, conversation: Option<&str>) -> Result<()> {
    let Some(id) = conversation else {
        return show_chat(app);
    };
    show_route(app, &format!("#/c/{id}"))
}

/// Opens one of the chat's pages by its hash (`#/knows`, `#/c/<id>`) and brings the window
/// forward. On the chat already, only the hash changes, so the page keeps its state.
pub fn show_route(app: &AppHandle, hash: &str) -> Result<()> {
    let win = main_window(app)?;
    let chat = app.state::<AppState>().config().chat_url();
    let on_chat = win
        .url()
        .map(|u| u.origin().ascii_serialization() == chat)
        .unwrap_or(false);
    if on_chat {
        let hash = serde_json::to_string(hash)?;
        win.eval(format!("window.location.hash = {hash};"))?;
    } else {
        win.navigate(chat_address(&chat, &app.state::<AppState>().config().locale, hash)?)?;
    }
    present(&win)
}

/// Opens the chat's Settings dialog and brings the window forward. On the chat's main page, its
/// own Settings button is clicked, so the page keeps its state. A page of the chat without one
/// (Today, the home screen) goes to the main page with `?app-settings=1`, which settings.js
/// takes as the same request; off the chat, `/` is loaded with it, and the server sends that on
/// to the main page too.
pub fn show_settings(app: &AppHandle) -> Result<()> {
    let win = main_window(app)?;
    let chat = app.state::<AppState>().config().chat_url();
    let on_chat = win
        .url()
        .map(|u| u.origin().ascii_serialization() == chat)
        .unwrap_or(false);
    if on_chat {
        win.eval(
            "{ const b = document.getElementById('settings-btn'); \
             if (b) b.click(); else location.assign('/chat/?app-settings=1' + location.search.replace(/^\\?/, '&')); }",
        )?;
    } else {
        let mut url = chat_address(&chat, &app.state::<AppState>().config().locale, "")?;
        url.query_pairs_mut().append_pair("app-settings", "1");
        win.navigate(url)?;
    }
    present(&win)
}

/// The chat's address as the window loads it: with the language picked on the setup page
/// (`?app-locale=de-CH`), which the chat takes when its page has none of its own yet (see
/// chat/static/i18n.js), so it doesn't ask again what the setup already did. `hash` is the chat's
/// route (`#/c/<id>`), or empty.
fn chat_address(chat: &str, locale: &str, hash: &str) -> Result<Url> {
    let mut url = Url::parse(chat)?;
    if let Some(tag) = crate::i18n::normalize(locale) {
        url.query_pairs_mut().append_pair("app-locale", tag);
    }
    if let Some(route) = hash.strip_prefix('#').filter(|r| !r.is_empty()) {
        url.set_fragment(Some(route));
    }
    Ok(url)
}

/// Loads the setup page (unless it is already open) and brings the window forward.
pub fn show_setup(app: &AppHandle) -> Result<()> {
    let win = main_window(app)?;
    if !on_setup(&win) {
        win.navigate(setup_url())?;
    }
    present(&win)
}

/// Whether the window shows the setup page.
fn on_setup(win: &WebviewWindow) -> bool {
    win.url().is_ok_and(|url| is_setup(&url))
}

/// Whether this is the setup page, whatever part of it (`#llama`) the window was sent to. The
/// window opens on it by an address without a path.
fn is_setup(url: &Url) -> bool {
    let setup = setup_url();
    (url.scheme(), url.host_str()) == (setup.scheme(), setup.host_str())
        && ["", "/", setup.path()].contains(&url.path())
}

/// What "Open Cedar" shows: the chat while it runs (or answers, on another computer), the setup
/// page otherwise.
pub fn show(app: &AppHandle) -> Result<()> {
    let state = app.state::<AppState>();
    if state.chat_ready() {
        show_chat(app)
    } else {
        show_setup(app)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_setup_page_is_known_by_each_of_its_addresses() {
        let setup = |rest: &str| {
            let base = if cfg!(windows) { "http://tauri.localhost" } else { "tauri://localhost" };
            is_setup(&Url::parse(&format!("{base}{rest}")).unwrap())
        };
        // As the window opens, and as the tray sends it there.
        assert!(setup("") && setup("/"));
        assert!(setup("/index.html") && setup("/index.html#llama"));
        assert!(!is_setup(&Url::parse("http://127.0.0.1:3000/chat/").unwrap()));
    }

    #[test]
    fn the_token_script_only_touches_the_chat_origin() {
        let s = token_script("http://127.0.0.1:13000", "abc\"def", "adm", true);
        assert!(s.contains(r#"window.location.origin === "http://127.0.0.1:13000""#));
        assert!(s.contains(r#"localStorage.setItem('cedar-chat-token', "abc\"def")"#));
        assert!(s.contains(r#"sessionStorage.setItem('cedar-chat-admin', "adm")"#));
        assert!(s.contains("window.__CEDAR_DESKTOP_APP__ = true;"));
        assert!(s.contains("window.__CEDAR_DESKTOP_GUIDE__ = true;"));
        // A remote chat: its own admin token, from its Settings, is left alone.
        let s = token_script("https://spark.t.ts.net", "tok", "", false);
        assert!(s.contains(r#"window.location.origin === "https://spark.t.ts.net""#));
        assert!(s.contains(r#"localStorage.setItem('cedar-chat-token', "tok")"#));
        assert!(!s.contains("cedar-chat-admin"));
        assert!(s.contains("window.__CEDAR_DESKTOP_APP__ = true;"));
        assert!(!s.contains("__CEDAR_DESKTOP_GUIDE__"));
        // The shortcut brings Cedar up wherever the chat is.
        assert_eq!(s.contains("window.__CEDAR_DESKTOP_SUMMON__ = true;"), crate::shortcut::available());
    }

    #[test]
    fn show_me_how_is_for_the_chat_on_this_computer() {
        let chat = "http://127.0.0.1:13000";
        let at = |u: &str, remote: bool| page_action(&Url::parse(u).unwrap(), chat, remote);
        let step = r#"{"id":"s1","number":2,"text":"Click Format","target":{"x":300,"y":0,"width":60,"height":22}}"#;
        let show = format!("{chat}/__cedar-app/guide/show?step={}", urlencoding(step));
        let start = format!("{chat}/__cedar-app/guide/start?labels={}", urlencoding(r#"{"done":"Fertig"}"#));
        // Caught wherever the chat is, so the window never loads the path.
        for url in [show.as_str(), start.as_str(), "http://127.0.0.1:13000/__cedar-app/guide/displays", "http://127.0.0.1:13000/__cedar-app/guide/wait", "http://127.0.0.1:13000/__cedar-app/guide/end"] {
            assert_eq!(at(url, true), Some(PageAction::Ignore), "{url}");
        }
        assert_eq!(at("http://127.0.0.1:13000/__cedar-app/guide/other", false), None);
        assert_eq!(at(&show.replace("13000", "13001"), false), None);
        if !crate::guide::available() {
            assert_eq!(at(&show, false), Some(PageAction::Ignore));
            return;
        }
        assert_eq!(at(&show, false), Some(PageAction::GuideShow(serde_json::from_str(step).unwrap())));
        assert_eq!(at(&start, false), Some(PageAction::GuideStart(serde_json::json!({ "done": "Fertig" }), None)));
        assert_eq!(
            at(&format!("{start}&display=5"), false),
            Some(PageAction::GuideStart(serde_json::json!({ "done": "Fertig" }), Some(5)))
        );
        assert_eq!(at("http://127.0.0.1:13000/__cedar-app/guide/displays", false), Some(PageAction::GuideDisplays));
        assert_eq!(at("http://127.0.0.1:13000/__cedar-app/guide/wait", false), Some(PageAction::GuideWait));
        assert_eq!(at("http://127.0.0.1:13000/__cedar-app/guide/end", false), Some(PageAction::GuideEnd));
        // What isn't a JSON object is not shown.
        assert_eq!(at("http://127.0.0.1:13000/__cedar-app/guide/show?step=%5B1%5D", false), Some(PageAction::Ignore));
        assert_eq!(at("http://127.0.0.1:13000/__cedar-app/guide/show", false), Some(PageAction::Ignore));
    }

    #[test]
    fn only_web_links_open_in_the_browser() {
        for url in [
            "file:///etc/passwd",
            "blob:http://127.0.0.1:13000/x",
            "javascript:alert(1)",
        ] {
            assert!(open_web_link(&Url::parse(url).unwrap()).is_err(), "{url}");
        }
    }

    #[test]
    fn a_file_dropped_beside_the_message_box_does_not_replace_the_chat() {
        for file in ["file:///Users/me/Report.pdf", "file:///C:/Users/me/Report.docx"] {
            let file = Url::parse(file).unwrap();
            assert_eq!(page_action(&file, "http://127.0.0.1:13000", false), Some(PageAction::Ignore), "{file}");
            assert_eq!(page_action(&file, "https://spark.t.ts.net", true), Some(PageAction::Ignore), "{file}");
        }
    }

    #[test]
    fn only_the_chats_own_requests_reach_the_app() {
        let chat = "http://127.0.0.1:13000";
        let at = |u: &str| page_action(&Url::parse(u).unwrap(), chat, false);
        assert_eq!(at("http://127.0.0.1:13000/__cedar-app/update/install"), Some(PageAction::Install));
        assert_eq!(at("http://127.0.0.1:13000/__cedar-app/update/dismiss?x=1"), Some(PageAction::Dismiss));
        assert_eq!(at("http://127.0.0.1:13000/__cedar-app/share/on"), Some(PageAction::ShareOn));
        assert_eq!(at("http://127.0.0.1:13000/__cedar-app/setup/model"), Some(PageAction::SetupModel));
        assert_eq!(at("http://127.0.0.1:13001/__cedar-app/setup/model"), None);
        assert_eq!(at("http://127.0.0.1:13000/__cedar-app/skills/choose"), Some(PageAction::SkillsChoose));
        assert_eq!(at("http://127.0.0.1:13000/__cedar-app/skills/show"), Some(PageAction::SkillsShow));
        assert_eq!(at("http://127.0.0.1:13000/__cedar-app/skills/suggested"), Some(PageAction::SkillsSuggested));
        assert_eq!(at("http://127.0.0.1:13000/__cedar-app/skills/other"), None);
        assert_eq!(at("http://127.0.0.1:13001/__cedar-app/skills/choose"), None);
        assert_eq!(at("http://127.0.0.1:13000/__cedar-app/share/off"), None);
        assert_eq!(at("http://127.0.0.1:13000/__cedar-app/update/other"), None);
        assert_eq!(at("http://127.0.0.1:13000/"), None);
        assert_eq!(at("http://127.0.0.1:13001/__cedar-app/update/install"), None);
        assert_eq!(at("https://example.com/__cedar-app/share/on"), None);
        let google = "https://accounts.google.com/o/oauth2/v2/auth?state=s&scope=a%20b";
        let open = format!("http://127.0.0.1:13000/__cedar-app/open?url={}", urlencoding(google));
        assert_eq!(at(&open), Some(PageAction::OpenInBrowser(Url::parse(google).unwrap())));
        assert_eq!(at("http://127.0.0.1:13000/__cedar-app/open?url=file%3A%2F%2F%2Fetc%2Fpasswd"), None);
        assert_eq!(at("http://127.0.0.1:13000/__cedar-app/open?url=http%3A%2F%2Fexample.com%2F"), None);
        assert_eq!(at("http://127.0.0.1:13000/__cedar-app/open"), None);
        assert_eq!(at(&open.replace("13000", "13001")), None);

        let remote = "https://spark.t.ts.net";
        let at = |u: &str| page_action(&Url::parse(u).unwrap(), remote, true);
        assert_eq!(at("https://spark.t.ts.net/__cedar-app/update/install"), Some(PageAction::Install));
        assert_eq!(at("https://spark.t.ts.net/__cedar-app/share/on"), Some(PageAction::Ignore));
        assert_eq!(at("https://spark.t.ts.net/__cedar-app/setup/model"), Some(PageAction::Ignore));
        assert_eq!(at("https://spark.t.ts.net/__cedar-app/skills/choose"), Some(PageAction::Ignore));
        assert_eq!(at("https://spark.t.ts.net/__cedar-app/skills/show"), Some(PageAction::Ignore));
        assert_eq!(at("https://spark.t.ts.net/__cedar-app/skills/suggested"), Some(PageAction::Ignore));
        assert_eq!(at("http://127.0.0.1:13000/__cedar-app/update/install"), None);
        // The screen that is recorded is this computer's, wherever the chat is.
        assert_eq!(at("https://spark.t.ts.net/__cedar-app/record/start?max=600"), Some(PageAction::RecordStart(Some(600), None)));
        assert_eq!(at("https://spark.t.ts.net/__cedar-app/record/start?max=60&display=2"), Some(PageAction::RecordStart(Some(60), Some(2))));
        assert_eq!(at("https://spark.t.ts.net/__cedar-app/record/start"), Some(PageAction::RecordStart(None, None)));
        assert_eq!(at("https://spark.t.ts.net/__cedar-app/record/displays"), Some(PageAction::RecordDisplays));
        assert_eq!(at("https://spark.t.ts.net/__cedar-app/record/stop"), Some(PageAction::RecordStop));
        assert_eq!(at("https://spark.t.ts.net/__cedar-app/record/cancel"), Some(PageAction::RecordCancel));
        assert_eq!(at("https://elsewhere.example/__cedar-app/record/start"), None);
        // The Keychain's passphrase, on a Mac; elsewhere the request is caught and nothing happens.
        let mac = crate::keychain::available();
        let on_mac = |action: PageAction| Some(if mac { action } else { PageAction::Ignore });
        assert_eq!(at("https://spark.t.ts.net/__cedar-app/passphrase/has"), on_mac(PageAction::PassphraseHas));
        assert_eq!(at("https://spark.t.ts.net/__cedar-app/passphrase/get"), on_mac(PageAction::PassphraseGet));
        assert_eq!(
            at("https://spark.t.ts.net/__cedar-app/passphrase/save?value=correct%20horse%26more"),
            on_mac(PageAction::PassphraseSave("correct horse&more".into()))
        );
        assert_eq!(at("https://spark.t.ts.net/__cedar-app/passphrase/save"), Some(PageAction::Ignore));
        assert_eq!(at("https://spark.t.ts.net/__cedar-app/passphrase/forget"), on_mac(PageAction::PassphraseForget));
        assert_eq!(at("https://elsewhere.example/__cedar-app/passphrase/get"), None);
    }

    /// The page says that it can be told of a summons, and changes the shortcut, which is this
    /// computer's. Without one, the request is caught and nothing happens.
    #[test]
    fn a_page_is_summoned_and_sets_the_shortcut_wherever_the_chat_is() {
        let at = |u: &str| page_action(&Url::parse(u).unwrap(), "https://spark.t.ts.net", true);
        let keys = |anyway| PageAction::ShortcutKeys("Ctrl+Option+Space".into(), anyway);
        for (path, action) in [
            ("summon/ready", PageAction::SummonReady),
            ("shortcut/show", PageAction::ShortcutSetting(true)),
            ("shortcut/hide", PageAction::ShortcutSetting(false)),
            ("shortcut/on", PageAction::ShortcutTurn(true)),
            ("shortcut/off", PageAction::ShortcutTurn(false)),
            ("shortcut/keys?value=Ctrl%2BOption%2BSpace", keys(false)),
            ("shortcut/keys?value=Ctrl%2BOption%2BSpace&anyway=1", keys(true)),
            ("shortcut/keys", PageAction::Ignore),
        ] {
            let expected = if crate::shortcut::available() { action } else { PageAction::Ignore };
            assert_eq!(at(&format!("https://spark.t.ts.net/__cedar-app/{path}")), Some(expected), "{path}");
            assert_eq!(at(&format!("https://elsewhere.example/__cedar-app/{path}")), None, "{path}");
        }
        assert_eq!(at("https://spark.t.ts.net/__cedar-app/shortcut/other"), None);
    }

    fn urlencoding(s: &str) -> String {
        url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
    }

    #[test]
    fn the_chat_address_carries_the_apps_language() {
        let at = |chat, locale, hash| chat_address(chat, locale, hash).unwrap().to_string();
        assert_eq!(at("http://127.0.0.1:13000", "de-CH", ""), "http://127.0.0.1:13000/?app-locale=de-CH");
        assert_eq!(at("http://127.0.0.1:13000", "", ""), "http://127.0.0.1:13000/");
        assert_eq!(at("http://127.0.0.1:13000", "xx", ""), "http://127.0.0.1:13000/");
        assert_eq!(
            at("https://spark.t.ts.net", "es-419", "#/c/abc"),
            "https://spark.t.ts.net/?app-locale=es-419#/c/abc"
        );
        assert_eq!(at("https://spark.t.ts.net", "", "#/c/abc"), "https://spark.t.ts.net/#/c/abc");
    }

    #[test]
    fn the_setup_page_is_the_apps_own_index() {
        let url = setup_url();
        assert_eq!(url.path(), "/index.html");
        assert_ne!(url.scheme(), "about");
    }
}
