//! The menu bar item (a tray icon on Windows). The app has no Dock icon or taskbar button while its
//! window is closed, so this is how it is reached. On a Mac a click opens the menu; on Windows a
//! left click opens the window and a right click the menu, as tray icons do there.

use crate::app::{self, AppState};
use crate::i18n::{t, tf};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

const OPEN: &str = "open";
const BROWSER: &str = "browser";
const COPY_TOKEN: &str = "copy_token";
const IPHONE: &str = "iphone";
const SETTINGS: &str = "settings";
const KNOWS: &str = "knows";
const SETUP: &str = "setup";
const RESTART: &str = "restart";
const LOGS: &str = "logs";
const UPDATE: &str = "update";
const QUIT: &str = "quit";

/// The menu's items with the text key of each, to relabel when the language changes, and the
/// update item, which [`show_update`] relabels as well.
struct TrayItems {
    labeled: Vec<(&'static str, MenuItem<tauri::Wry>)>,
    update: MenuItem<tauri::Wry>,
}

pub fn build(app: &AppHandle) -> tauri::Result<()> {
    let mut labeled = Vec::new();
    let mut item = |id: &str, key: &'static str| -> tauri::Result<MenuItem<tauri::Wry>> {
        let it = MenuItem::with_id(app, id, t(key), true, None::<&str>)?;
        labeled.push((key, it.clone()));
        Ok(it)
    };
    let open = item(OPEN, "tray.open")?;
    let browser = item(BROWSER, "tray.browser")?;
    let copy_token = item(COPY_TOKEN, "tray.copy_token")?;
    let iphone = item(IPHONE, "tray.phone")?;
    let settings = item(SETTINGS, "tray.settings")?;
    let knows = item(KNOWS, "tray.knows")?;
    let setup = item(SETUP, "tray.setup")?;
    let restart = item(RESTART, "tray.restart")?;
    let logs = item(LOGS, "tray.logs")?;
    let quit = item(QUIT, "tray.quit")?;
    let update = MenuItem::with_id(app, UPDATE, t("tray.check_updates"), true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &open,
            &browser,
            &copy_token,
            &iphone,
            &PredefinedMenuItem::separator(app)?,
            &settings,
            &knows,
            &setup,
            &restart,
            &logs,
            &update,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;
    // A template image on a Mac, tinted to the menu bar; Windows draws icons as they are, and a
    // black mark would vanish on a dark taskbar, so there it is the app icon in colour.
    #[cfg(target_os = "macos")]
    let icon = tauri::image::Image::from_bytes(include_bytes!("../tray-icon.png"))?;
    #[cfg(not(target_os = "macos"))]
    let icon = tauri::image::Image::from_bytes(include_bytes!("../tray-icon-color.png"))?;
    TrayIconBuilder::with_id("main")
        .icon(icon)
        .icon_as_template(cfg!(target_os = "macos"))
        .tooltip("Cedar")
        .menu(&menu)
        .show_menu_on_left_click(cfg!(target_os = "macos"))
        .on_menu_event(|app, event| handle(app, event.id().as_ref()))
        .on_tray_icon_event(|tray, event| {
            if cfg!(target_os = "macos") {
                return;
            }
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                if let Err(e) = crate::window::show(tray.app_handle()) {
                    eprintln!("showing the window: {e:#}");
                }
            }
        })
        .build(app)?;
    app.manage(TrayItems { labeled, update });
    #[cfg(any(target_os = "macos", windows))]
    show_shortcut(app);
    Ok(())
}

/// Has the menu show the shortcut (see shortcut.rs) beside "Open Cedar", as it stands each time
/// the menu opens: other keys may have been picked, or another keyboard. Tauri can't: it never
/// takes the keys off an item again, and knows only those of a US keyboard.
#[cfg(target_os = "macos")]
fn show_shortcut(app: &AppHandle) {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::NSString;
    use std::ptr::NonNull;

    #[link(name = "AppKit", kind = "framework")]
    extern "C" {
        static NSMenuDidBeginTrackingNotification: &'static NSString;
    }

    let app = app.clone();
    let opens = block2::RcBlock::new(move |notification: NonNull<AnyObject>| {
        let (key, held) = crate::shortcut::in_menu(&app).unwrap_or_default();
        // SAFETY: a live notification, which is about a live menu, on the main thread. Any other
        // menu of the app's has no such item.
        unsafe {
            let menu: &AnyObject = msg_send![notification.as_ref(), object];
            let item: Option<&AnyObject> = msg_send![menu, itemWithTitle: &*NSString::from_str(&t("tray.open"))];
            if let Some(item) = item {
                let _: () = msg_send![item, setKeyEquivalent: &*NSString::from_str(&key)];
                let _: () = msg_send![item, setKeyEquivalentModifierMask: held];
            }
        }
    });
    // SAFETY: the center lives as long as the app does, and keeps the block for good.
    unsafe {
        let center: &AnyObject = msg_send![class!(NSNotificationCenter), defaultCenter];
        let _observer: Retained<AnyObject> = msg_send![
            center,
            addObserverForName: NSMenuDidBeginTrackingNotification,
            object: None::<&AnyObject>,
            queue: None::<&AnyObject>,
            usingBlock: &*opens,
        ];
    }
}

/// Has the menu show the shortcut (see shortcut.rs) beside "Open Cedar", as it stands now: after a
/// tab, which sets it to the right, as the keys of a menu are.
#[cfg(windows)]
pub fn show_shortcut(app: &AppHandle) {
    let Some(items) = app.try_state::<TrayItems>() else {
        return;
    };
    // One & would underline the character after it.
    let keys = crate::shortcut::in_menu(app).map(|keys| format!("\t{}", keys.replace('&', "&&")));
    if let Some((key, open)) = items.labeled.iter().find(|(key, _)| *key == "tray.open") {
        let _ = open.set_text(t(key) + keys.as_deref().unwrap_or_default());
    }
}

/// The second item in the menu bar while the screen is recorded for the chat's Actions page (see
/// recorder.rs): a red light. The window is out of the way meanwhile, so this is how the
/// recording is stopped: a click on it, or "Stop Recording" in its menu (a right click).
const RECORDING: &str = "recording";
const STOP_RECORDING: &str = "stop_recording";

/// Show the recording light. Tray icons are made on the main thread.
pub fn show_recording(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if handle.tray_by_id(RECORDING).is_some() {
            return;
        }
        let built = (|| -> tauri::Result<()> {
            let stop = MenuItem::with_id(&handle, STOP_RECORDING, t("tray.stop_recording"), true, None::<&str>)?;
            let menu = Menu::with_items(&handle, &[&stop])?;
            TrayIconBuilder::with_id(RECORDING)
                .icon(tauri::image::Image::from_bytes(include_bytes!("../tray-icon-recording.png"))?)
                .icon_as_template(false)
                .tooltip(t("tray.stop_recording"))
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| {
                    if event.id().as_ref() == STOP_RECORDING {
                        crate::recorder::stop(app);
                    }
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                        crate::recorder::stop(tray.app_handle());
                    }
                })
                .build(&handle)?;
            Ok(())
        })();
        if let Err(e) = built {
            eprintln!("showing the recording light: {e:#}");
        }
    });
}

/// Take the recording light away again.
pub fn hide_recording(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let _ = handle.remove_tray_by_id(RECORDING);
    });
}

/// Puts the menu into the language just picked (see `commands::set_locale`).
pub fn relabel(app: &AppHandle) {
    let Some(items) = app.try_state::<TrayItems>() else {
        return;
    };
    for (key, item) in &items.labeled {
        let _ = item.set_text(t(key));
    }
    #[cfg(windows)]
    show_shortcut(app);
    show_update(app, &app.state::<AppState>().update());
}

/// "Update to Cedar 0.2.0…" once a newer release is known, so it can be found with the window
/// closed; the window's banner then asks before installing.
pub fn show_update(app: &AppHandle, s: &crate::update::UpdateStatus) {
    let Some(items) = app.try_state::<TrayItems>() else {
        return;
    };
    let (text, enabled) = match (s.state, &s.version) {
        ("downloading" | "installing", _) => (t("tray.installing_update"), false),
        ("checking", _) => (t("tray.checking_updates"), false),
        (_, Some(v)) => (tf("tray.update_to", &[("version", v)]), true),
        _ => (t("tray.check_updates"), s.enabled),
    };
    let _ = items.update.set_text(text);
    let _ = items.update.set_enabled(enabled);
}

fn handle(app: &AppHandle, id: &str) {
    let state = app.state::<AppState>();
    let result = match id {
        OPEN => crate::window::show(app),
        BROWSER => open::that(state.config().chat_url()).map_err(Into::into),
        COPY_TOKEN => copy_to_clipboard(state.config().chat_token()),
        // The chat's Settings dialog; until the chat runs, the setup page is where things are set.
        SETTINGS if state.chat_ready() => crate::window::show_settings(app),
        // What Cedar knows, the chat's page of memories and records.
        KNOWS if state.chat_ready() => crate::window::show_route(app, "#/knows"),
        SETUP | IPHONE | SETTINGS | KNOWS => crate::window::show_setup(app),
        LOGS => open::that(&state.paths.logs).map_err(Into::into),
        UPDATE => {
            if state.update().version.is_none() {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(e) = crate::update::check(&app, true).await {
                        eprintln!("checking for updates: {e:#}");
                    }
                });
            }
            // The banner (on the chat or the setup page) says what was found and asks.
            crate::window::show(app)
        }
        RESTART => {
            tauri::async_runtime::spawn(app::restart(app.clone()));
            Ok(())
        }
        QUIT => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                app.state::<AppState>().supervisor.stop().await;
                app.exit(0);
            });
            Ok(())
        }
        _ => Ok(()),
    };
    if let Err(e) = result {
        eprintln!("menu action {id}: {e:#}");
    }
}

/// `pbcopy`, which every Mac has, or `clip.exe` on Windows; the token is short-lived in the
/// clipboard either way. Both are ASCII here (a hex token, a URL), which `clip` takes as it is.
pub fn copy_to_clipboard(text: &str) -> anyhow::Result<()> {
    use std::io::Write;
    let program = if cfg!(windows) { "clip" } else { "pbcopy" };
    let mut child = crate::proc::std_command(program)
        .stdin(std::process::Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(text.as_bytes())?;
    }
    child.wait()?;
    Ok(())
}
