//! Cedar among the other applications, for the shortcut that summons it (see shortcut.rs): whether
//! it is in front, having its window come up on the desktop the person is on, and giving the
//! keyboard back to the application they were in. All of it on the main thread. Windows needs less
//! of it than a Mac.
#![cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]

#[cfg(any(target_os = "macos", windows))]
pub use system::in_front;
#[cfg(windows)]
pub use system::to_dialog;
pub use system::{move_to_shown_desktop, stay, step_aside, watch};

#[cfg(target_os = "macos")]
mod system {
    use crate::window::main_window;
    use anyhow::Result;
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::NSString;
    use std::ptr::NonNull;
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
    use std::time::{Duration, Instant};
    use tauri::{ActivationPolicy, AppHandle, WebviewWindow};

    /// The application to give the keyboard back to, by its process number.
    static BEFORE: AtomicI32 = AtomicI32::new(0);

    /// Cedar was put away, and its window is still to be closed (see [`close_once_away`]).
    static CLOSING: AtomicBool = AtomicBool::new(false);

    /// How often to look whether another application has the keyboard, and for how long.
    const LOOK: Duration = Duration::from_millis(20);
    const GIVE_UP: Duration = Duration::from_secs(1);

    #[link(name = "AppKit", kind = "framework")]
    extern "C" {
        static NSWorkspaceDidActivateApplicationNotification: &'static NSString;
        static NSWorkspaceApplicationKey: &'static NSString;
    }

    /// Follows, from now on, which other application had the keyboard last.
    pub fn watch() {
        let activated = RcBlock::new(|notification: NonNull<AnyObject>| {
            // SAFETY: a live notification of the workspace, which says what application it is about.
            let application: Option<&AnyObject> = unsafe {
                let about: &AnyObject = msg_send![notification.as_ref(), userInfo];
                msg_send![about, objectForKey: NSWorkspaceApplicationKey]
            };
            application.inspect(|application| remember(application));
        });
        // SAFETY: the workspace lives as long as the app does. Its notifications come on the main
        // thread, and its center keeps the block for good.
        unsafe {
            let workspace: &AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
            let front: Option<&AnyObject> = msg_send![workspace, frontmostApplication];
            front.inspect(|front| remember(front));
            let center: &AnyObject = msg_send![workspace, notificationCenter];
            let _observer: Retained<AnyObject> = msg_send![
                center,
                addObserverForName: NSWorkspaceDidActivateApplicationNotification,
                object: None::<&AnyObject>,
                queue: None::<&AnyObject>,
                usingBlock: &*activated,
            ];
        }
    }

    fn remember(application: &AnyObject) {
        /// NSApplicationActivationPolicyRegular
        const REGULAR: isize = 0;
        // SAFETY: a live application of the workspace's; neither takes an argument.
        let (pid, policy): (i32, isize) =
            unsafe { (msg_send![application, processIdentifier], msg_send![application, activationPolicy]) };
        // The lock screen comes in front too, and is no application one goes back to.
        if policy == REGULAR && pid != std::process::id() as i32 {
            BEFORE.store(pid, Ordering::Relaxed);
        }
    }

    /// Gives the keyboard to that application. `false` when it is gone.
    fn give_back() -> bool {
        // SAFETY: a process number that is no application's gives nil; no options are asked for.
        unsafe {
            let before: Option<&AnyObject> = msg_send![
                class!(NSRunningApplication),
                runningApplicationWithProcessIdentifier: BEFORE.load(Ordering::Relaxed)
            ];
            before.is_some_and(|before| msg_send![before, activateWithOptions: 0usize])
        }
    }

    /// Whether Cedar is in front: its window is up where the person is looking, and the keyboard is
    /// Cedar's (the window's own, or that of a dialog it opened).
    pub fn in_front(app: &AppHandle) -> bool {
        main_window(app).is_ok_and(|win| active() && win.is_visible().unwrap_or(false) && on_shown_desktop(&win))
    }

    /// Puts the window away as closing it does, and gives the keyboard back to the application the
    /// person was in before.
    pub fn step_aside(app: &AppHandle) -> Result<()> {
        // In full screen macOS doesn't hide it. Cedar keeps its own desktop, and the display goes
        // back to the other application's.
        if main_window(app)?.is_fullscreen()? && give_back() {
            return Ok(());
        }
        // macOS goes back to that application only when all of Cedar hides. With the window closed,
        // or Cedar out of the Dock, at the same time, it mostly picked another; so both wait.
        app.hide()?;
        CLOSING.store(true, Ordering::Relaxed);
        close_once_away(app.clone(), Instant::now());
        Ok(())
    }

    /// The rest of [`step_aside`], once another application has the keyboard, or after a second.
    fn close_once_away(app: AppHandle, since: Instant) {
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(LOOK).await;
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || {
                if !CLOSING.load(Ordering::Relaxed) || !hidden() {
                    return; // it was brought back meanwhile
                }
                if active() && since.elapsed() < GIVE_UP {
                    return close_once_away(handle, since);
                }
                let _ = main_window(&handle).map(|win| win.hide());
                let _ = handle.set_activation_policy(ActivationPolicy::Accessory);
            });
        });
    }

    /// Cedar comes up: a window that was still to be closed stays. macOS calls Cedar hidden for a
    /// moment longer.
    pub fn stay() {
        CLOSING.store(false, Ordering::Relaxed);
    }

    /// Cedar has the keyboard.
    fn active() -> bool {
        // SAFETY: the application object lives as long as the app, and `isActive` takes nothing.
        unsafe { msg_send![shared_application(), isActive] }
    }

    /// Cedar is hidden as a whole, like after Cmd+H.
    fn hidden() -> bool {
        // SAFETY: as above.
        unsafe { msg_send![shared_application(), isHidden] }
    }

    fn shared_application() -> &'static AnyObject {
        // SAFETY: Tauri made the application object before anything here runs.
        unsafe { msg_send![class!(NSApplication), sharedApplication] }
    }

    /// Has the window come up on the desktop the person is on, over an application in full screen
    /// too. By itself macOS slides to the desktop the window was last on, even when it was closed
    /// there, and gives the keyboard to the application used there last.
    pub fn move_to_shown_desktop(win: &WebviewWindow) -> Result<()> {
        /// NSWindowCollectionBehaviorMoveToActiveSpace
        const MOVE_TO_ACTIVE_SPACE: usize = 1 << 1;
        let ns_window = win.ns_window()? as *mut AnyObject;
        // SAFETY: a live window of Tauri's; neither changes anything but its behavior.
        unsafe {
            let behavior: usize = msg_send![&*ns_window, collectionBehavior];
            let _: () = msg_send![&*ns_window, setCollectionBehavior: behavior | MOVE_TO_ACTIVE_SPACE];
        }
        Ok(())
    }

    /// The window is on a desktop that a display shows now.
    fn on_shown_desktop(win: &WebviewWindow) -> bool {
        // SAFETY: a live window of Tauri's, and `isOnActiveSpace` takes nothing.
        win.ns_window().is_ok_and(|ns_window| unsafe { msg_send![&*(ns_window as *mut AnyObject), isOnActiveSpace] })
    }
}

#[cfg(windows)]
mod system {
    use crate::window::main_window;
    use anyhow::Result;
    use tauri::{AppHandle, WebviewWindow};
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetAncestor, GetForegroundWindow, GetWindow, SetForegroundWindow, GA_ROOTOWNER, GW_ENABLEDPOPUP,
    };

    pub fn watch() {}

    /// Whether Cedar is in front: its window is up, and the one that has the keyboard is that
    /// window or a dialog it opened.
    pub fn in_front(app: &AppHandle) -> bool {
        // SAFETY: neither takes more than a window's number, or none.
        let front = unsafe { GetAncestor(GetForegroundWindow(), GA_ROOTOWNER) };
        main_window(app).is_ok_and(|win| win.is_visible().unwrap_or(false) && win.hwnd().is_ok_and(|cedar| cedar.0 == front))
    }

    /// Puts the window away as closing it does. The keyboard goes to the window behind it, the one
    /// the person was in before.
    pub fn step_aside(app: &AppHandle) -> Result<()> {
        let win = main_window(app)?;
        if dialog(&win)?.is_some() {
            // Were the window hidden, this would stay up and keep the keyboard.
            return Ok(win.minimize()?);
        }
        Ok(win.hide()?)
    }

    /// Gives the keyboard to the dialog that the window has open, if there is one.
    pub fn to_dialog(win: &WebviewWindow) -> Result<()> {
        if let Some(dialog) = dialog(win)? {
            // SAFETY: it takes no more than a window's number.
            unsafe { SetForegroundWindow(dialog) };
        }
        Ok(())
    }

    /// The dialog that the window has open, to choose a file say: until that is closed, the window
    /// itself hears nothing.
    fn dialog(win: &WebviewWindow) -> Result<Option<HWND>> {
        let cedar = win.hwnd()?.0;
        // SAFETY: a live window of Tauri's; neither takes more than its number.
        let dialog = unsafe { (IsWindowEnabled(cedar) == 0).then(|| GetWindow(cedar, GW_ENABLEDPOPUP)) };
        Ok(dialog.filter(|dialog| !dialog.is_null()))
    }

    pub fn stay() {}

    /// Windows does so by itself with a window that was put away. To one that is open on another
    /// desktop, it takes the person instead.
    pub fn move_to_shown_desktop(_: &WebviewWindow) -> Result<()> {
        Ok(())
    }
}

/// A system where no shortcut summons Cedar.
#[cfg(not(any(target_os = "macos", windows)))]
mod system {
    use anyhow::Result;
    use tauri::{AppHandle, WebviewWindow};

    pub fn watch() {}

    pub fn step_aside(_: &AppHandle) -> Result<()> {
        Ok(())
    }

    pub fn stay() {}

    pub fn move_to_shown_desktop(_: &WebviewWindow) -> Result<()> {
        Ok(())
    }
}
