//! The shortcut that summons Cedar from any application, Ctrl+Cmd+C: it hears the keys, asks the
//! rules what they come to (summon.rs), and has the window do it (window.rs, front.rs).
//!
//! macOS is asked for this one combination (Carbon's hot keys, the only way it has) rather than
//! for every key pressed. That takes no permission, says when the keys are let go, and leaves
//! the application in front out of it. Only on a Mac so far.
//!
//! The chat's page (chat/static/summon.js) says through the window (see `window::PageAction`)
//!
//!   /__cedar-app/summon/ready      that it can be told of a summons, each time it is loaded
//!
//! and hears of each as a `cedar-summon` event on its window. An older one, on another computer,
//! says nothing, and the shortcut only brings the window up.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use crate::summon::{Action, Event, Rules};
use crate::{front, window};
use std::sync::Mutex;
use std::time::Instant;
use tauri::{AppHandle, Manager};

/// The keys, as the menu takes them.
const KEYS: &str = "Ctrl+Cmd+C";

/// Whether the app has a shortcut to summon it: on a Mac.
pub fn available() -> bool {
    cfg!(target_os = "macos")
}

/// Listens for the shortcut from now on, and says which keys it is. `None` where there is none,
/// and when macOS refuses it, since another application has it to itself.
pub fn start(app: &AppHandle) -> Option<&'static str> {
    if !available() {
        return None;
    }
    app.manage(Mutex::new(Rules::default()));
    front::watch();
    match mac::listen(app) {
        Ok(()) => Some(KEYS),
        Err(status) => {
            eprintln!("macOS refused the shortcut {KEYS}: {status}");
            None
        }
    }
}

/// Another page takes the window's place, or the same one anew. It can't be told of a summons
/// before it says so.
pub fn page_loads(app: &AppHandle) {
    heard(app, Event::PageLoads);
}

/// The page can be told of a summons from now on, and is, if one is still waiting for it.
pub fn page_ready(app: &AppHandle) {
    let up = window::main_window(app).is_ok_and(|win| win.is_visible().unwrap_or(false));
    heard(app, Event::PageReady { up });
}

/// Something happened to the keys, or to the page in the window: does what the rules make of it.
fn heard(app: &AppHandle, event: Event) {
    let Some(rules) = app.try_state::<Mutex<Rules>>() else {
        return; // no shortcut here
    };
    let actions = rules.lock().unwrap().on(event, Instant::now());
    for action in actions {
        let done = match action {
            Action::Come => window::come_forward(app),
            Action::TellPage => window::tell_summoned(app),
            Action::Leave => front::step_aside(app),
        };
        if let Err(e) = done {
            eprintln!("summoning Cedar: {e:#}");
        }
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::{heard, Event};
    use std::ffi::{c_ulong, c_void};
    use std::ptr::null_mut;
    use tauri::AppHandle;

    #[repr(C)]
    struct EventType {
        class: u32,
        kind: u32,
    }

    #[repr(C)]
    struct HotKeyId {
        signature: u32,
        id: u32,
    }

    /// kEventClassKeyboard, 'keyb'
    const KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
    /// kEventHotKeyPressed
    const PRESSED: u32 = 5;
    /// kEventHotKeyReleased
    const RELEASED: u32 = 6;
    /// kVK_ANSI_C: where the C is on a US keyboard, whatever the key says on this one.
    const KEY: u32 = 8;
    /// controlKey | cmdKey
    const MODIFIERS: u32 = (1 << 12) | (1 << 8);
    /// kEventHotKeyExclusive
    const EXCLUSIVE: u32 = 1;

    #[link(name = "Carbon", kind = "framework")]
    extern "C" {
        fn GetApplicationEventTarget() -> *mut c_void;
        fn InstallEventHandler(
            target: *mut c_void,
            handler: extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32,
            count: c_ulong,
            types: *const EventType,
            data: *mut c_void,
            installed: *mut *mut c_void,
        ) -> i32;
        fn GetEventKind(event: *mut c_void) -> u32;
        fn RegisterEventHotKey(
            key: u32,
            modifiers: u32,
            id: HotKeyId,
            target: *mut c_void,
            options: u32,
            registered: *mut *mut c_void,
        ) -> i32;
        fn UnregisterEventHotKey(registered: *mut c_void) -> i32;
    }

    /// Asks macOS for the shortcut, or says why it refused (an OSStatus).
    pub fn listen(app: &AppHandle) -> Result<(), i32> {
        let types = [PRESSED, RELEASED].map(|kind| EventType { class: KEYBOARD, kind });
        // Kept for as long as the app runs, like the handler that is given it.
        let app: *mut AppHandle = Box::into_raw(Box::new(app.clone()));
        // SAFETY: on the main thread, with `types` alive during the call.
        ok(unsafe {
            InstallEventHandler(
                GetApplicationEventTarget(),
                on_keys,
                types.len() as c_ulong,
                types.as_ptr(),
                app.cast(),
                null_mut(),
            )
        })?;
        // macOS takes the same keys from any number of applications, without a word when another
        // has them to itself and gets every press. Asking for that too, for a moment, tells.
        let alone = register(EXCLUSIVE)?;
        // SAFETY: on the main thread, with what was just registered.
        unsafe { UnregisterEventHotKey(alone) };
        register(0).map(|_| ())
    }

    fn register(options: u32) -> Result<*mut c_void, i32> {
        let mut registered = null_mut();
        let id = HotKeyId { signature: u32::from_be_bytes(*b"cedr"), id: 1 };
        // SAFETY: on the main thread; `registered` is written to when it succeeds.
        ok(unsafe { RegisterEventHotKey(KEY, MODIFIERS, id, GetApplicationEventTarget(), options, &mut registered) })?;
        Ok(registered)
    }

    fn ok(status: i32) -> Result<(), i32> {
        if status == 0 {
            Ok(())
        } else {
            Err(status)
        }
    }

    extern "C" fn on_keys(_next: *mut c_void, event: *mut c_void, app: *mut c_void) -> i32 {
        // SAFETY: called on the main thread with a live event, and with the handle `listen` left.
        let (kind, app) = unsafe { (GetEventKind(event), &*app.cast::<AppHandle>()) };
        heard(
            app,
            match kind {
                PRESSED => Event::Pressed { in_front: crate::front::in_front(app) },
                _ => Event::Released,
            },
        );
        0
    }
}

#[cfg(not(target_os = "macos"))]
mod mac {
    use tauri::AppHandle;

    pub fn listen(_: &AppHandle) -> Result<(), i32> {
        Ok(())
    }
}
