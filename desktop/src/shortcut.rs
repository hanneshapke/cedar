//! The shortcut that summons Cedar from any application, Ctrl+Cmd+C on a Mac and Win+Alt+C on
//! Windows until the person picks other keys: it hears them, asks the rules what they come to
//! (summon.rs), and has the window do it (window.rs, front.rs).
//!
//! The system is asked for this one combination rather than for every key pressed: macOS for one
//! of Carbon's hot keys, the only way it has, and Windows for one of its own (shortcut/windows.rs).
//! That takes no permission, and leaves the application in front out of it.
//!
//! The chat's page (chat/static/summon.js) says through the window (see `window::PageAction`)
//!
//!   /__cedar-app/summon/ready      that it can be told of a summons, each time it is loaded
//!
//! and hears of each as a `cedar-summon` event on its window. An older one, on another computer,
//! says nothing, and the shortcut only brings the window up.
//!
//! The setting (chat/static/summon-settings.js) says, or asks for:
//!
//!   /__cedar-app/shortcut/show            it is on display: a press doesn't put Cedar away
//!   /__cedar-app/shortcut/hide            it no longer is
//!   /__cedar-app/shortcut/on              the shortcut, on
//!   /__cedar-app/shortcut/off             or off
//!   /__cedar-app/shortcut/keys?value=…    these keys, as summon/keys.rs writes them on a Mac; also
//!                                         with &anyway=1, though macOS uses them itself, or they
//!                                         write something
//!
//! and hears back as `cedar-shortcut` events, each with a `detail` that says how things stand (the
//! first one comes when the page is ready):
//!
//!   {"on": true, "keys": ["Ctrl", "Cmd", "C"], "heard": true, "asked": null}
//!
//! `heard` is false while Cedar doesn't hear those keys: the shortcut is off, or another
//! application has them to itself. After shortcut/keys, `asked` has what became of the keys:
//!
//!   {"value": "Ctrl+Option+Space", "keys": ["Ctrl", "Option", "Space"], "refused": "macos"}
//!
//! with the reason they are not the shortcut, "few", "key", "macos", "writes" or "taken" (see
//! `Refusal`), or null when they are.
//!
//! What is chosen is kept in this computer's config.json, whichever computer the chat is on.
#![cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]

use crate::app::AppState;
use crate::config::Config;
use crate::summon::keys::{Keys, Refusal, Shortcut};
use crate::summon::{Action, Event, Rules};
use crate::{front, window};
#[cfg(target_os = "macos")]
use mac::{listen, Carbon as Os};
#[cfg(not(any(target_os = "macos", windows)))]
use nowhere::{listen, Nowhere as Os};
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::Instant;
use tauri::{AppHandle, Manager};
#[cfg(windows)]
use windows::{listen, User32 as Os};

#[cfg(windows)]
mod windows;

/// The keys in service. All of this runs on the main thread, the only one Carbon answers, and the
/// only one that Windows takes a hot key back from.
type InService = Mutex<Shortcut<Os>>;

/// Whether the app has a shortcut to summon it: on a Mac, and on Windows.
pub fn available() -> bool {
    cfg!(any(target_os = "macos", windows))
}

/// Listens for the shortcut from now on, unless it is turned off.
pub fn start(app: &AppHandle) {
    if !available() {
        return;
    }
    app.manage(Mutex::new(Rules::default()));
    app.manage(InService::new(Shortcut::new(Os)));
    front::watch();
    if let Err(status) = listen(app) {
        eprintln!("the system tells of no shortcut: {status}");
    }
    serve(app);
}

/// Another page takes the window's place, or the same one anew. It can't be told of a summons
/// before it says so.
pub fn page_loads(app: &AppHandle) {
    heard(app, Event::PageLoads);
}

/// The page can be told of a summons from now on, and is, if one is still waiting for it. It hears
/// how the shortcut stands too: Settings lists the keys before anyone opens their page.
pub fn page_ready(app: &AppHandle) {
    let up = window::main_window(app).is_ok_and(|win| win.is_visible().unwrap_or(false));
    heard(app, Event::PageReady { up });
    answer(app, Value::Null);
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
            Action::Check => {
                serve(app);
                Ok(())
            }
        };
        if let Err(e) = done {
            eprintln!("summoning Cedar: {e:#}");
        }
    }
}

/// The setting is on display from now on, or no longer.
pub fn setting(app: &AppHandle, shown: bool) {
    heard(app, Event::Setting { shown });
    if shown {
        answer(app, Value::Null);
    }
}

/// The person turned the shortcut on or off.
pub fn turn(app: &AppHandle, on: bool) {
    keep(app, |cfg| cfg.shortcut_off = !on);
    serve(app);
    answer(app, Value::Null);
}

/// The person pressed these keys for the shortcut; `anyway`, though they have another use. When
/// they will do they summon Cedar at once, even where the shortcut was turned off.
pub fn change(app: &AppHandle, pressed: &str, anyway: bool) {
    let keys = Keys::parse(pressed);
    let names = keys.as_ref().map(|keys| keys.names(&Os)).unwrap_or_default();
    let changed = keys.and_then(|keys| {
        app.state::<InService>().lock().unwrap().change(keys.clone(), anyway)?;
        keep(app, |cfg| {
            cfg.shortcut = keys.written::<Os>();
            cfg.shortcut_off = false;
        });
        Ok(())
    });
    answer(app, json!({ "value": pressed, "keys": names, "refused": changed.err().map(why) }));
}

/// What a menu shows beside the item that opens Cedar (see `Keys::in_menu`), as things stand now;
/// `None` while nothing summons it.
#[cfg(target_os = "macos")]
pub fn in_menu(app: &AppHandle) -> Option<(String, usize)> {
    let in_service = app.try_state::<InService>()?;
    serve(app);
    let shortcut = in_service.lock().unwrap();
    shortcut.heard().map(|keys| keys.in_menu(&Os))
}

/// The same on Windows, whose menus take a text.
#[cfg(windows)]
pub fn in_menu(app: &AppHandle) -> Option<String> {
    let in_service = app.try_state::<InService>()?;
    let shortcut = in_service.lock().unwrap();
    let names = shortcut.heard()?.names(&Os);
    Some(names.iter().map(|name| crate::i18n::key_name(name)).collect::<Vec<_>>().join("+"))
}

/// Has the keys that were chosen summon Cedar, or none while the shortcut is turned off.
fn serve(app: &AppHandle) {
    let cfg = app.state::<AppState>().config();
    let in_service = app.state::<InService>();
    let mut shortcut = in_service.lock().unwrap();
    if cfg.shortcut_off {
        shortcut.clear();
    } else {
        shortcut.serve(chosen(&cfg));
    }
}

fn chosen(cfg: &Config) -> Keys {
    Keys::chosen::<Os>(&cfg.shortcut)
}

fn keep(app: &AppHandle, change: impl FnOnce(&mut Config)) {
    if let Err(e) = app.state::<AppState>().update_config(change) {
        eprintln!("keeping the shortcut: {e:#}");
    }
}

/// Tells the setting how things stand, and what became of the keys it asked for, if it did. The
/// menu shows it on Windows; on a Mac it asks each time it opens.
fn answer(app: &AppHandle, asked: Value) {
    #[cfg(windows)]
    crate::tray::show_shortcut(app);
    let cfg = app.state::<AppState>().config();
    let detail = json!({
        "on": !cfg.shortcut_off,
        "keys": chosen(&cfg).names(&Os),
        "heard": app.state::<InService>().lock().unwrap().heard().is_some(),
        "asked": asked,
    });
    let Ok(win) = window::main_window(app) else {
        return;
    };
    let _ = win.eval(format!("window.dispatchEvent(new CustomEvent('cedar-shortcut', {{ detail: {detail} }}));"));
}

fn why(refusal: Refusal) -> &'static str {
    match refusal {
        Refusal::Few => "few",
        Refusal::Key => "key",
        Refusal::MacOs => "macos",
        Refusal::Writes => "writes",
        Refusal::Taken => "taken",
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::{heard, Event};
    use crate::summon::keys::{Conventions, Keys, System, ALL_HELD, MAC};
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};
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
    /// kEventHotKeyExclusive
    const EXCLUSIVE: u32 = 1;
    /// kUCKeyActionDisplay: what is written on the key, rather than what pressing it does.
    const DISPLAY: u16 = 3;
    /// kUCKeyTranslateNoDeadKeysMask: ^ for the key that puts one on the next letter.
    const NO_DEAD_KEYS: u32 = 1;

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
        fn CopySymbolicHotKeys(list: *mut *mut NSArray<NSDictionary<NSString, NSNumber>>) -> i32;
        static kTISPropertyUnicodeKeyLayoutData: &'static NSString;
        fn TISCopyCurrentKeyboardLayoutInputSource() -> *mut AnyObject;
        fn TISGetInputSourceProperty(source: *const AnyObject, name: &NSString) -> *const AnyObject;
        fn LMGetKbdType() -> u8;
        fn UCKeyTranslate(
            layout: *const c_void,
            key: u16,
            action: u16,
            modifiers: u32,
            keyboard: u32,
            options: u32,
            dead_keys: *mut u32,
            room: c_ulong,
            length: *mut c_ulong,
            text: *mut u16,
        ) -> i32;
    }

    pub struct Carbon;

    /// An EventHotKeyRef.
    pub struct HotKey(*mut c_void);

    // SAFETY: nothing but Carbon looks behind the address, and it is asked on the main thread.
    unsafe impl Send for HotKey {}

    impl System for Carbon {
        type Given = HotKey;
        const CONVENTIONS: Conventions = MAC;

        fn writes(&self, key: u32) -> Option<String> {
            let (mut text, mut length, mut dead_keys) = ([0u16; 8], 0, 0);
            // SAFETY: on the main thread. The source is Cedar's to release, and has its layout, an
            // NSData, for as long; no more is written than there is room for.
            ok(unsafe {
                let source = Retained::from_raw(TISCopyCurrentKeyboardLayoutInputSource())?;
                let layout = TISGetInputSourceProperty(&*source, kTISPropertyUnicodeKeyLayoutData).as_ref()?;
                UCKeyTranslate(
                    msg_send![layout, bytes],
                    key as u16,
                    DISPLAY,
                    0,
                    LMGetKbdType().into(),
                    NO_DEAD_KEYS,
                    &mut dead_keys,
                    text.len() as c_ulong,
                    &mut length,
                    text.as_mut_ptr(),
                )
            })
            .ok()?;
            String::from_utf16(&text[..length as usize]).ok()
        }

        fn own(&self) -> Vec<Keys> {
            let mut list = null_mut();
            // SAFETY: on the main thread. The list, of dictionaries of numbers, is Cedar's to
            // release.
            let list = unsafe {
                CopySymbolicHotKeys(&mut list);
                Retained::from_raw(list)
            };
            let hot_keys = list.iter().flat_map(|list| list.iter());
            hot_keys
                .filter_map(|hot_key| {
                    let of = |name| hot_key.objectForKey(&NSString::from_str(name));
                    of("kHISymbolicHotKeyEnabled").filter(|on| on.as_bool())?;
                    Some(Keys {
                        held: of("kHISymbolicHotKeyModifiers")?.as_u32() & ALL_HELD,
                        key: of("kHISymbolicHotKeyCode")?.as_u32(),
                    })
                })
                .collect()
        }

        fn ask(&self, keys: &Keys, alone: bool) -> Result<HotKey, i32> {
            let mut hot_key = null_mut();
            let id = HotKeyId { signature: u32::from_be_bytes(*b"cedr"), id: 1 };
            let options = if alone { EXCLUSIVE } else { 0 };
            // SAFETY: on the main thread; `hot_key` is written to when it succeeds.
            ok(unsafe { RegisterEventHotKey(keys.key, keys.held, id, GetApplicationEventTarget(), options, &mut hot_key) })?;
            Ok(HotKey(hot_key))
        }

        fn give_back(&self, HotKey(hot_key): HotKey) {
            // SAFETY: on the main thread, with what `ask` got.
            unsafe { UnregisterEventHotKey(hot_key) };
        }
    }

    /// Hears, from now on, of the keys that [`Carbon`] asked for, or says why it can't (an
    /// OSStatus).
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
        })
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

/// No shortcut summons Cedar here, and nothing asks for one.
#[cfg(not(any(target_os = "macos", windows)))]
mod nowhere {
    use crate::summon::keys::{Conventions, Keys, System, WINDOWS};
    use tauri::AppHandle;

    pub struct Nowhere;

    impl System for Nowhere {
        type Given = ();
        const CONVENTIONS: Conventions = WINDOWS;

        fn writes(&self, _: u32) -> Option<String> {
            None
        }

        fn own(&self) -> Vec<Keys> {
            Vec::new()
        }

        fn ask(&self, _: &Keys, _: bool) -> Result<(), i32> {
            Ok(())
        }

        fn give_back(&self, _: ()) {}
    }

    pub fn listen(_: &AppHandle) -> Result<(), i32> {
        Ok(())
    }
}
