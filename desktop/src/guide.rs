//! "Show me how" and "Do it for me": what the app puts on the screen while a guide run shows
//! the user a step, or an operator run makes one itself (see "Showing the user how" and "Doing
//! it while the user watches" in the README). The chat page follows the run and tells the app, by
//! sending the window to `/__cedar-app/guide/…` (see window.rs):
//!
//!     guide/displays              say which displays there are (`{displays: [{id, name, width,
//!                                 height, main}]}` follows), for the user to choose one
//!     guide/start?labels=<json>   the user allowed Cedar to look: step aside and show the panel
//!                                 (&display=<id>: on that display, not the main one)
//!     guide/show?step=<json>      a step: mark its place on the screen and say it in the panel
//!     guide/wait                  the step was answered: clear the mark while Cedar looks again
//!     guide/end                   the response is over: take everything down, bring Cedar back
//!
//! Two windows do it. The overlay covers the display the user chose (the main one unless said), is transparent and lets every click
//! through to what is under it; the mark is drawn in it. The panel is small, says the step and
//! has Done, I'm stuck and Stop, and takes a click without taking the keyboard from the
//! application the user works in. What the user answers goes back to the page as a
//! `cedar-guide` event (`{answer: "done" | "stuck" | "stop"}`), and the page tells cedar.
//! Esc pressed twice quickly, in whatever application, is Stop: the way out when Cedar has the
//! pointer and the panel is hard to reach.
//!
//! All of it was tried first in `spike-overlay/`, whose README says what works and why each
//! odd-looking call below is there. Only on a Mac so far.

use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

pub const OVERLAY: &str = "guide-overlay";
pub const PANEL: &str = "guide-panel";

/// Whether this app can show steps on the screen.
pub fn available() -> bool {
    cfg!(target_os = "macos")
}

/// What the two windows show now. Sent to them whenever it changes, and when one of them says
/// it has loaded.
#[derive(Default)]
pub struct Guide {
    shown: Mutex<Shown>,
    /// The Esc key is being watched (see [`watch_escape`]).
    watching: AtomicBool,
}

/// Two presses of a key count as one double press when the second starts this soon after the
/// first.
const DOUBLE_PRESS: Duration = Duration::from_millis(500);
/// How often the Esc key is looked at; a press lasts several times as long.
const KEY_POLL: Duration = Duration::from_millis(15);

/// Tells a double press from what a key is seen to be doing, look after look.
#[derive(Default)]
struct DoublePress {
    down: bool,
    pressed: Option<Instant>,
}

impl DoublePress {
    /// The key is `down` (or not) at `now`: whether that completes a double press.
    fn saw(&mut self, down: bool, now: Instant) -> bool {
        let pressed = down && !self.down;
        self.down = down;
        if !pressed {
            return false;
        }
        match self.pressed.take() {
            Some(first) if now.duration_since(first) <= DOUBLE_PRESS => true,
            _ => {
                self.pressed = Some(now);
                false
            }
        }
    }
}

/// While a guide is up, watch the Esc key, and stop the guide when it is pressed twice. The key
/// is looked at rather than listened for: that takes no permission, leaves every press to the
/// application it was meant for, and works while another application has the keyboard, which
/// is always.
fn watch_escape(app: &AppHandle) {
    if !cfg!(target_os = "macos") || app.state::<Guide>().watching.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let mut presses = DoublePress::default();
        loop {
            std::thread::sleep(KEY_POLL);
            let guide = app.state::<Guide>();
            if !guide.shown.lock().unwrap().active {
                guide.watching.store(false, Ordering::SeqCst);
                // A guide that started in this very moment found the watch still on.
                if !guide.shown.lock().unwrap().active || guide.watching.swap(true, Ordering::SeqCst) {
                    return;
                }
            }
            if presses.saw(mac::escape_down(), Instant::now()) {
                guide.watching.store(false, Ordering::SeqCst);
                stop(&app);
                return;
            }
        }
    });
}

/// Stop, from the panel's button or the Esc key: the page stops the response, and the guide
/// comes down here whatever becomes of that.
fn stop(app: &AppHandle) {
    let shown = update(app, |s| s.step = None);
    if !shown.active {
        return;
    }
    paint(app, &shown);
    push(app, json!({ "answer": "stop", "id": null }));
    end(app);
}

#[derive(Default, Clone)]
struct Shown {
    /// A guide is going on: the windows are up.
    active: bool,
    /// The panel's words, in the user's language (the page has the translations).
    labels: Value,
    /// The step being shown: `{id, number, text, target?, screen}`; `None` while Cedar looks.
    step: Option<Value>,
}

impl Shown {
    fn payload(&self) -> Value {
        json!({ "labels": self.labels, "step": self.step })
    }
}

fn update(app: &AppHandle, change: impl FnOnce(&mut Shown)) -> Shown {
    let guide = app.state::<Guide>();
    let mut shown = guide.shown.lock().unwrap();
    change(&mut shown);
    shown.clone()
}

/// Tell both windows what to show.
fn paint(app: &AppHandle, shown: &Shown) {
    use tauri::Emitter;
    for label in [OVERLAY, PANEL] {
        let _ = app.emit_to(label, "guide", shown.payload());
    }
}

/// Tell the chat page what the user answered in the panel.
fn push(app: &AppHandle, detail: Value) {
    if let Some(win) = app.get_webview_window(crate::window::MAIN) {
        let _ = win.eval(format!("window.dispatchEvent(new CustomEvent('cedar-guide', {{ detail: {detail} }}));"));
    }
}

/// The user allowed Cedar to look at the screen: Cedar's own window goes out of the way, and
/// the panel says that Cedar is looking.
pub fn start(app: &AppHandle, labels: Value, display: Option<u32>) {
    let shown = update(app, |s| *s = Shown { active: true, labels, step: None });
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Err(e) = mac::raise(&handle, display) {
            eprintln!("showing the guide: {e:#}");
            // Nothing to show steps with: say so, and the page keeps them in the conversation.
            update(&handle, |s| s.active = false);
            push(&handle, json!({ "failed": format!("{e:#}") }));
            return;
        }
        paint(&handle, &shown);
        watch_escape(&handle);
    });
}

/// Tell the page which displays there are. Called from the window's navigation handler, on
/// the main thread, where the system lists them.
pub fn displays(app: &AppHandle) {
    push(app, json!({ "displays": crate::recorder::screens() }));
}

/// Show a step: its mark on the screen and its words in the panel.
pub fn show(app: &AppHandle, step: Value) {
    let shown = update(app, |s| s.step = Some(step));
    if shown.active {
        paint(app, &shown);
    }
}

/// The step is answered: the mark goes, and the panel says that Cedar is looking again.
pub fn wait(app: &AppHandle) {
    let shown = update(app, |s| s.step = None);
    if shown.active {
        paint(app, &shown);
    }
}

/// The response is over: the windows go and Cedar's own comes back.
pub fn end(app: &AppHandle) {
    let mut was = Shown::default();
    update(app, |s| was = std::mem::take(s));
    if !was.active {
        return;
    }
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        mac::lower(&handle);
        if let Err(e) = crate::window::main_window(&handle).and_then(|win| crate::window::present(&win)) {
            eprintln!("showing the window: {e:#}");
        }
    });
}

/// A window of the guide has loaded its page: tell it what to show.
#[tauri::command]
pub fn guide_ready(app: AppHandle) -> Value {
    app.state::<Guide>().shown.lock().unwrap().payload()
}

/// A button of the panel: `done`, `stuck` or `stop`.
#[tauri::command]
pub fn guide_answer(app: AppHandle, answer: String) {
    if answer == "stop" {
        return stop(&app);
    }
    if !matches!(answer.as_str(), "done" | "stuck") {
        return;
    }
    // The mark goes at once, before cedar looks at the screen again.
    let mut step = None;
    let shown = update(&app, |s| step = s.step.take());
    paint(&app, &shown);
    let id = step.as_ref().and_then(|s| s["id"].as_str()).map(String::from);
    push(&app, json!({ "answer": answer, "id": id }));
}

#[cfg(target_os = "macos")]
mod mac {
    use super::{OVERLAY, PANEL};
    use anyhow::{anyhow, Context, Result};
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::{class, msg_send};
    use tauri::utils::config::BackgroundThrottlingPolicy;
    use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

    /// Above the menu bar (24) and an open menu (101), so a mark can sit on either.
    const LEVEL: isize = 1000;
    const PANEL_SIZE: (f64, f64) = (380.0, 172.0);
    /// How far the panel keeps from the screen's right and bottom edges.
    const PANEL_MARGIN: (f64, f64) = (24.0, 96.0);

    fn ns_window(win: &WebviewWindow) -> Result<*mut AnyObject> {
        Ok(win.ns_window().context("the window has no NSWindow")? as *mut AnyObject)
    }

    /// Put a window above everything, on every Space (full-screen ones too), and keep it up
    /// when the application hides itself (see [`raise`]).
    fn float(win: &WebviewWindow, level: isize) -> Result<()> {
        let ns_window = ns_window(win)?;
        // canJoinAllSpaces | stationary | ignoresCycle | fullScreenAuxiliary
        let behaviour: usize = (1 << 0) | (1 << 4) | (1 << 6) | (1 << 8);
        // SAFETY: on the main thread, with a window Tauri made; each setter takes the type given.
        unsafe {
            let _: () = msg_send![&*ns_window, setLevel: level];
            let _: () = msg_send![&*ns_window, setCollectionBehavior: behaviour];
            let _: () = msg_send![&*ns_window, setCanHide: false];
            let _: () = msg_send![&*ns_window, setHidesOnDeactivate: false];
        }
        Ok(())
    }

    /// Make the panel an `NSPanel` that doesn't activate Cedar when it is clicked, so the
    /// application the user works in keeps the keyboard. Tauri makes plain windows only, so the
    /// class is changed under it; the style alone does nothing once the window exists, which is
    /// what the private `_setPreventsActivation:` is for.
    fn as_panel(win: &WebviewWindow) -> Result<()> {
        let ns_window = ns_window(win)?;
        let panel = AnyClass::get(c"NSPanel").ok_or_else(|| anyhow!("no NSPanel class"))?;
        // SAFETY: on the main thread, with a window Tauri made, which has room for an NSPanel
        // (its own class is larger by a field that nothing reads once the class is another).
        unsafe {
            objc2::ffi::object_setClass(ns_window, panel);
            let mask: usize = msg_send![&*ns_window, styleMask];
            // NSWindowStyleMaskNonactivatingPanel
            let _: () = msg_send![&*ns_window, setStyleMask: mask | (1 << 7)];
            let _: () = msg_send![&*ns_window, setBecomesKeyOnlyIfNeeded: true];
            let responds: bool = msg_send![&*ns_window, respondsToSelector: objc2::sel!(_setPreventsActivation:)];
            if responds {
                let _: () = msg_send![&*ns_window, _setPreventsActivation: true];
            }
        }
        Ok(())
    }

    /// Show a window without making it, or Cedar, the active one.
    fn order_front(win: &WebviewWindow) -> Result<()> {
        let ns_window = ns_window(win)?;
        // SAFETY: on the main thread, with a live window.
        unsafe {
            let _: () = msg_send![&*ns_window, orderFrontRegardless];
        }
        Ok(())
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Rect {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGDisplayBounds(display: u32) -> Rect;
        fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
    }

    /// Whether the Esc key is held down right now, on the keyboard itself: a press Cedar makes
    /// for the user (an operator run may) is not one of theirs.
    pub fn escape_down() -> bool {
        // kCGEventSourceStateHIDSystemState, kVK_Escape
        const HARDWARE: i32 = 1;
        const ESCAPE: u16 = 53;
        // SAFETY: reads the state of a key; any key may be asked about.
        unsafe { CGEventSourceKeyState(HARDWARE, ESCAPE) }
    }

    /// Where the display to show the steps on is, in points from the main display's top left
    /// corner: the one the user chose (by the number the system knows it by), else, or when
    /// that one is no longer connected, the main one.
    fn bounds(app: &AppHandle, display: Option<u32>) -> Result<Rect> {
        // SAFETY: any number may be asked about; one that is no display gives an empty box.
        let chosen = display.map(|id| unsafe { CGDisplayBounds(id) }).filter(|r| r.width >= 16.0 && r.height >= 16.0);
        if let Some(chosen) = chosen {
            return Ok(chosen);
        }
        let monitor = app.primary_monitor()?.ok_or_else(|| anyhow!("no display"))?;
        let size = monitor.size().to_logical::<f64>(monitor.scale_factor());
        let origin = monitor.position().to_logical::<f64>(monitor.scale_factor());
        Ok(Rect { x: origin.x, y: origin.y, width: size.width, height: size.height })
    }

    /// Put the overlay over the display and the panel in its bottom right corner. The windows
    /// are kept between guides, and the next one may be on another display.
    fn place(overlay: &WebviewWindow, panel: &WebviewWindow, on: Rect) -> Result<()> {
        overlay.set_size(tauri::LogicalSize::new(on.width, on.height))?;
        overlay.set_position(tauri::LogicalPosition::new(on.x, on.y))?;
        panel.set_position(tauri::LogicalPosition::new(
            on.x + on.width - PANEL_SIZE.0 - PANEL_MARGIN.0,
            on.y + on.height - PANEL_SIZE.1 - PANEL_MARGIN.1,
        ))?;
        Ok(())
    }

    fn build(app: &AppHandle, on: Rect) -> Result<(WebviewWindow, WebviewWindow)> {
        if let (Some(overlay), Some(panel)) = (app.get_webview_window(OVERLAY), app.get_webview_window(PANEL)) {
            place(&overlay, &panel, on)?;
            return Ok((overlay, panel));
        }
        let (origin, size) = (tauri::LogicalPosition::new(on.x, on.y), tauri::LogicalSize::new(on.width, on.height));
        // A page in a window that isn't its application's active one is slowed down by WebKit,
        // and these never are the active one.
        let overlay = WebviewWindowBuilder::new(app, OVERLAY, WebviewUrl::App("guide-overlay.html".into()))
            .title("Cedar")
            .background_throttling(BackgroundThrottlingPolicy::Disabled)
            .transparent(true)
            .decorations(false)
            .shadow(false)
            .resizable(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .visible_on_all_workspaces(true)
            .focused(false)
            .focusable(false)
            .visible(false)
            // Kept out of the screenshots cedar takes, as far as the system honours it; the
            // mark is cleared before cedar looks again anyway.
            .content_protected(true)
            .position(origin.x, origin.y)
            .inner_size(size.width, size.height)
            .build()
            .context("making the overlay")?;
        overlay.set_ignore_cursor_events(true)?;
        float(&overlay, LEVEL)?;

        let panel = WebviewWindowBuilder::new(app, PANEL, WebviewUrl::App("guide-panel.html".into()))
            .title("Cedar")
            .background_throttling(BackgroundThrottlingPolicy::Disabled)
            .transparent(true)
            .decorations(false)
            .resizable(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .visible_on_all_workspaces(true)
            .focused(false)
            .focusable(false)
            .visible(false)
            .content_protected(true)
            .position(
                origin.x + size.width - PANEL_SIZE.0 - PANEL_MARGIN.0,
                origin.y + size.height - PANEL_SIZE.1 - PANEL_MARGIN.1,
            )
            .inner_size(PANEL_SIZE.0, PANEL_SIZE.1)
            .build()
            .context("making the panel")?;
        as_panel(&panel)?;
        float(&panel, LEVEL + 1)?;
        Ok((overlay, panel))
    }

    /// Cedar steps aside and the guide's windows come up. Its own window goes, it stops being a
    /// regular application, and it hides itself: that hands the keyboard back to the application
    /// the user was in before, which is the one cedar should see in front. The overlay and the
    /// panel stay up through the hiding (`setCanHide: false`).
    pub fn raise(app: &AppHandle, display: Option<u32>) -> Result<()> {
        let (overlay, panel) = build(app, bounds(app, display)?)?;
        if let Ok(main) = crate::window::main_window(app) {
            let _ = main.hide();
        }
        let _ = app.set_activation_policy(tauri::ActivationPolicy::Accessory);
        // SAFETY: on the main thread; `hide:` takes its sender, which may be nil.
        unsafe {
            let ns_app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let _: () = msg_send![ns_app, hide: None::<&AnyObject>];
        }
        order_front(&overlay)?;
        order_front(&panel)
    }

    /// Take the guide's windows down. They are kept for the next guide.
    pub fn lower(app: &AppHandle) {
        for label in [OVERLAY, PANEL] {
            if let Some(win) = app.get_webview_window(label) {
                let _ = win.hide();
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod mac {
    use anyhow::{bail, Result};
    use tauri::AppHandle;

    pub fn raise(_: &AppHandle, _: Option<u32>) -> Result<()> {
        bail!("steps can't be shown on this system's screen yet")
    }

    pub fn lower(_: &AppHandle) {}

    pub fn escape_down() -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The key can be asked about without any permission, and nobody is pressing it in a test.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_escape_key_can_be_looked_at() {
        assert!(!mac::escape_down());
    }

    #[test]
    fn two_quick_presses_are_a_double_press_and_a_held_key_or_two_slow_ones_are_not() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);

        let mut presses = DoublePress::default();
        assert!(!presses.saw(true, at(0)));
        assert!(!presses.saw(true, at(15)), "still the first press");
        assert!(!presses.saw(false, at(80)));
        assert!(presses.saw(true, at(200)));
        // The double press is used up: a third press starts over.
        assert!(!presses.saw(false, at(260)));
        assert!(!presses.saw(true, at(300)));

        let mut slow = DoublePress::default();
        assert!(!slow.saw(true, at(0)));
        assert!(!slow.saw(false, at(50)));
        assert!(!slow.saw(true, at(700)), "too late to be the second of two");
        assert!(!slow.saw(false, at(750)));
        assert!(slow.saw(true, at(900)), "but it is the first of the next two");

        let mut held = DoublePress::default();
        assert!(!held.saw(true, at(0)));
        assert!(!held.saw(true, at(2000)));
    }
}
