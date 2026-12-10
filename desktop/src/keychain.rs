//! The passphrase memory exports are encrypted with, kept in the Mac's Keychain for the chat's
//! Memory page (chat/static/memory.js) and handed back only after Touch ID.
//!
//! An export leaves cedar as a file encrypted to a passphrase, and an import needs that
//! passphrase again. In a browser the person types it every time. In the app they can let the
//! Keychain keep it: the app asks macOS to confirm it is them (Touch ID, an Apple Watch, or the
//! account's password on a Mac without either) before it reads the item, each time. The item is
//! a generic password in the login keychain, readable by Cedar alone, and never synced.
//!
//! The page asks through the window (see `window::PageAction`):
//!
//!   /__cedar-app/passphrase/has            say whether one is kept (nothing is asked of the person)
//!   /__cedar-app/passphrase/get            hand over the kept passphrase, after Touch ID
//!   /__cedar-app/passphrase/save?value=…   keep this one (the page just exported or imported with it)
//!   /__cedar-app/passphrase/forget         keep none
//!
//! and hears back as `cedar-passphrase` events on its window, each with a `detail`:
//!
//!   {"action": "has", "state": "kept"}       or "none"
//!   {"action": "get", "state": "found", "passphrase": "…"}
//!   {"action": "get", "state": "none"}       none is kept: the page asks for one and offers to keep it
//!   {"action": "get", "state": "denied"}     the person cancelled, or macOS could not ask
//!   {"action": "save", "state": "saved"}     or "failed"
//!   {"action": "forget", "state": "none"}
//!
//! One passphrase is kept per chat address, so a chat on another computer is never handed the
//! one kept for this computer's. Only on a Mac: elsewhere the page is not told the app can do
//! this (`window.__CEDAR_DESKTOP_KEYCHAIN__`) and types the passphrase as in a browser.

use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

/// Whether the app can keep a passphrase: on a Mac.
pub fn available() -> bool {
    cfg!(target_os = "macos")
}

/// Tell the chat page what became of its request.
fn push(app: &AppHandle, detail: Value) {
    let Some(win) = app.get_webview_window(crate::window::MAIN) else {
        return;
    };
    let _ = win.eval(format!(
        "window.dispatchEvent(new CustomEvent('cedar-passphrase', {{ detail: {detail} }}));"
    ));
}

/// Say whether a passphrase is kept for the chat at `origin`, so the page can offer to forget it.
pub fn has(app: &AppHandle, origin: String) {
    let state = if store::read(&origin).is_some() { "kept" } else { "none" };
    push(app, json!({ "action": "has", "state": state }));
}

/// Hand the passphrase kept for the chat at `origin` to the page, once the person confirmed.
pub fn get(app: &AppHandle, origin: String) {
    let app = app.clone();
    // The system's prompt blocks until it is answered; the window's thread must not wait for it.
    std::thread::spawn(move || {
        let detail = match store::read(&origin) {
            None => json!({ "action": "get", "state": "none" }),
            Some(passphrase) => {
                if store::confirm(&crate::i18n::t("keychain.reason")) {
                    json!({ "action": "get", "state": "found", "passphrase": passphrase })
                } else {
                    json!({ "action": "get", "state": "denied" })
                }
            }
        };
        push(&app, detail);
    });
}

/// Keep `passphrase` for the chat at `origin`, in place of the one kept before.
pub fn save(app: &AppHandle, origin: String, passphrase: String) {
    let state = if !passphrase.is_empty() && store::write(&origin, &passphrase) { "saved" } else { "failed" };
    push(app, json!({ "action": "save", "state": state }));
}

/// Keep none for the chat at `origin`.
pub fn forget(app: &AppHandle, origin: String) {
    store::delete(&origin);
    push(app, json!({ "action": "forget", "state": "none" }));
}

#[cfg(target_os = "macos")]
mod store {
    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_foundation::{NSError, NSString};
    use objc2_local_authentication::{LAContext, LAPolicy};
    use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};
    use std::sync::mpsc::channel;

    /// The Keychain item's service; its account is the chat's address.
    const SERVICE: &str = "Cedar memory export passphrase";

    pub fn read(origin: &str) -> Option<String> {
        String::from_utf8(get_generic_password(SERVICE, origin).ok()?).ok()
    }

    pub fn write(origin: &str, passphrase: &str) -> bool {
        set_generic_password(SERVICE, origin, passphrase.as_bytes()).is_ok()
    }

    pub fn delete(origin: &str) {
        let _ = delete_generic_password(SERVICE, origin);
    }

    /// Ask macOS to confirm it is the Mac's owner: Touch ID, an Apple Watch, or the account's
    /// password. `reason` finishes the system's sentence "Cedar is trying to …". Blocks until
    /// the person answers.
    pub fn confirm(reason: &str) -> bool {
        let (answer, answered) = channel::<bool>();
        let reply = RcBlock::new(move |ok: Bool, _error: *mut NSError| {
            let _ = answer.send(ok.as_bool());
        });
        // SAFETY: the context is used from this thread only, and the block, which macOS calls
        // on a queue of its own, owns everything it touches (a channel's sending end).
        unsafe {
            let context = LAContext::new();
            if context.canEvaluatePolicy_error(LAPolicy::DeviceOwnerAuthentication).is_err() {
                // A Mac without a password, say: nothing can confirm who is asking.
                return false;
            }
            context.evaluatePolicy_localizedReason_reply(
                LAPolicy::DeviceOwnerAuthentication,
                &NSString::from_str(reason),
                &reply,
            );
            // The context must outlive the prompt, so the answer is awaited inside this block.
            answered.recv().unwrap_or(false)
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod store {
    pub fn read(_origin: &str) -> Option<String> {
        None
    }

    pub fn write(_origin: &str, _passphrase: &str) -> bool {
        false
    }

    pub fn delete(_origin: &str) {}

    pub fn confirm(_reason: &str) -> bool {
        false
    }
}
