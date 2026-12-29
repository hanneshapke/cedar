//! Cedar for macOS and Windows: a menu bar (tray) app that runs the cedar agent server and its chat
//! UI from the binaries bundled next to it, with Docker Desktop (or OrbStack, Colima, Rancher
//! Desktop) for the sandboxes and a model server of the user's choosing. See README.md in this
//! directory.

// A GUI program on Windows: no console window next to it (debug builds keep one for the logs).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod commands;
mod config;
mod docker;
mod front;
mod guide;
mod i18n;
mod installer;
mod keychain;
mod llamaserver;
mod llamasetup;
mod macsetup;
mod models;
mod notify;
mod paths;
mod proc;
mod pull;
mod recorder;
mod remote;
mod shortcut;
mod skillsdir;
mod summon;
mod supervisor;
mod tailscale;
mod tray;
mod tssetup;
mod update;
mod window;
mod winsetup;

use app::AppState;
use config::Config;
use paths::Paths;
use tauri::Manager;

fn main() {
    let builder = tauri::Builder::default();
    // On a Mac, LaunchServices keeps it to one instance; on Windows a second start shows the first.
    #[cfg(windows)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _, _| {
        if let Err(e) = window::show(app) {
            eprintln!("showing the window: {e:#}");
        }
    }));
    builder
        .plugin(tauri_plugin_updater::Builder::new().build())
        // The folder picker of Settings → Skills (skillsdir.rs).
        .plugin(tauri_plugin_dialog::init())
        // Where the chat's Actions page fetches a screen recording the app made for it.
        .register_uri_scheme_protocol(recorder::SCHEME, |ctx, request| {
            recorder::serve(ctx.app_handle(), &request)
        })
        .setup(|app| {
            // A menu bar app until its window is shown: window::present switches to a regular
            // app (Dock icon, Command-Tab) and closing the window switches back.
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            let handle = app.handle().clone();
            let paths = Paths::resolve(&handle)?;
            let cfg = Config::load_or_create(&paths.config())?;
            i18n::set_locale(&cfg.locale);
            let exe_dir = std::env::current_exe()?
                .parent()
                .ok_or("the executable has no parent directory")?
                .to_path_buf();
            app.manage(AppState::new(paths, cfg.clone(), exe_dir));
            app.manage(guide::Guide::default());

            let shortcut = shortcut::start(&handle);
            tray::build(&handle, shortcut)?;
            let win = window::create(&handle, &cfg)?;
            // Bring the window forward on launch: a menu bar app's window opens behind the
            // frontmost app, which left Mac users hunting for Open Cedar in the menu bar.
            if let Err(e) = window::present(&win) {
                eprintln!("showing the window: {e:#}");
            }
            notify::start(handle.clone());
            update::start(handle.clone());
            tauri::async_runtime::spawn(llamasetup::detect(handle.clone()));
            tauri::async_runtime::spawn(app::bootstrap(handle));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_status,
            commands::recheck,
            commands::install_docker,
            commands::finish_docker_setup,
            commands::install_tailscale,
            commands::list_models,
            commands::save_model_server,
            commands::install_llama,
            commands::cancel_llama,
            commands::remove_llama,
            commands::set_llama_stopped,
            commands::set_llama_experimental,
            commands::set_browser,
            commands::set_computer,
            commands::open_chat,
            commands::open_in_browser,
            commands::open_url,
            commands::open_logs,
            commands::copy_token,
            commands::set_share,
            commands::copy_share_url,
            commands::share_qr,
            commands::check_for_updates,
            commands::install_update,
            commands::dismiss_update,
            commands::set_check_updates,
            commands::set_locale,
            commands::connect_remote,
            commands::choose_local,
            commands::disconnect_remote,
            commands::unlock_remote,
            commands::connect_tailscale,
            guide::guide_ready,
            guide::guide_answer,
        ])
        .build(tauri::generate_context!())
        .expect("Cedar could not start")
        .run(|app, event| match event {
            // Closing the window hides it; the app goes back to being a menu bar (tray) item.
            tauri::RunEvent::WindowEvent {
                label,
                event: tauri::WindowEvent::CloseRequested { api, .. },
                ..
            } => {
                api.prevent_close();
                if let Some(win) = app.get_webview_window(&label) {
                    let _ = win.hide();
                }
                #[cfg(target_os = "macos")]
                let _ = app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            }
            // Cedar opened again while it runs, from Spotlight or Finder, say. macOS brings back a
            // window that is up or minimized by itself; a closed one is only hidden (above), and
            // comes back only if the app shows it. As it was, unlike with `window::show`, which may
            // go to another page and lose a form being filled in.
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen {
                has_visible_windows: false,
                ..
            } => window::reveal(app),
            // An exit request without a code comes from the system: Command-Q while the window
            // is up, or the last window closing. The window is only ever hidden, never closed,
            // so this is a quit, and the Exit handler below stops the servers.
            tauri::RunEvent::ExitRequested { .. } => {}
            // Whatever ends the app, take the servers down with it.
            tauri::RunEvent::Exit => {
                // Stopping can take a while (cedar lets active runs record their state), and the
                // main thread is blocked meanwhile; don't leave a frozen window up for it.
                for win in app.webview_windows().values() {
                    let _ = win.hide();
                }
                let state = app.state::<AppState>();
                tauri::async_runtime::block_on(async {
                    // Together, so a quit waits for one grace period at most.
                    tokio::join!(state.supervisor.stop(), state.llama.stop());
                    state.stop_share().await;
                });
            }
            _ => {}
        });
}
