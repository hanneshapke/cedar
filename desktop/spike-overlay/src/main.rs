//! A throwaway that answers what guide mode's overlay needs to know before it is built into the
//! app (see README.md): a transparent window over the whole display that lets clicks through,
//! draws above the menu bar, can be kept out of screenshots, and a small panel that takes a click
//! without taking the keyboard away from the application the user works in.
//!
//!     cargo run                          the three windows, to look at and try by hand
//!     cargo run -- --self-test           tries it all itself, writes out/report.json, and quits
//!     cargo run -- --level 25            the overlay's window level on a Mac (default 1000)
//!     cargo run -- --no-throttle         the pages keep drawing at full speed in the background
//!     cargo run -- --nspanel             the panel as a non-activating NSPanel (a Mac only)
//!     cargo run -- --out DIR             where the report and the captures go (default ./out)

use enigo::{Button, Coordinate, Direction, Enigo, Mouse, Settings};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};
use tauri::utils::config::BackgroundThrottlingPolicy;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

/// Everything below is in screen points from the main display's top left corner: the units the
/// `computer` tool's positions are in, and what the overlay's marks are given in.
const TARGET: (f64, f64, f64, f64) = (200.0, 200.0, 400.0, 300.0);
const PANEL: (f64, f64, f64, f64) = (700.0, 200.0, 320.0, 190.0);
/// The middle of the panel's Done button (ui/panel.html puts it at 10,60, 100 by 30).
const PANEL_DONE: (i32, i32) = (760, 275);
/// A box inside the target, a point on its (6 point wide) left edge, and one in its middle.
const BOX: (i32, i32, i32, i32) = (300, 280, 200, 140);
const ON_EDGE: (i32, i32) = (303, 350);
const INSIDE: (i32, i32) = (400, 350);
/// A filled mark in the menu bar's strip, and its middle.
const IN_MENU_BAR: (i32, i32, i32, i32) = (300, 2, 100, 18);
const MENU_BAR_MIDDLE: (i32, i32) = (350, 11);

#[derive(Default)]
struct Seen {
    ready: HashSet<String>,
    drawn: u32,
    got: u32,
    target_clicks: u32,
    panel_clicks: u32,
    overlay_geometry: Value,
    excluded: bool,
    mark: usize,
}

struct Spike {
    seen: Mutex<Seen>,
    out: PathBuf,
}

#[tauri::command]
fn ready(state: State<'_, Spike>, label: String, geometry: Value) {
    let mut seen = state.seen.lock().unwrap();
    if label == "overlay" {
        seen.overlay_geometry = geometry;
    }
    seen.ready.insert(label);
}

#[tauri::command]
fn got(state: State<'_, Spike>) {
    state.seen.lock().unwrap().got += 1;
}

#[tauri::command]
fn drawn(state: State<'_, Spike>) {
    state.seen.lock().unwrap().drawn += 1;
}

#[tauri::command]
fn clicked(state: State<'_, Spike>, label: String) {
    let mut seen = state.seen.lock().unwrap();
    match label.as_str() {
        "target" => seen.target_clicks += 1,
        _ => seen.panel_clicks += 1,
    }
}

fn marks(which: usize) -> Value {
    let (x, y, w, h) = BOX;
    let (mx, my, mw, mh) = IN_MENU_BAR;
    match which % 4 {
        0 => json!([{ "kind": "box", "x": x, "y": y, "w": w, "h": h, "label": "1" }]),
        1 => json!([{ "kind": "box", "x": mx, "y": my, "w": mw, "h": mh, "fill": true }]),
        2 => json!([
            { "kind": "box", "x": x, "y": y, "w": w, "h": h, "label": "1" },
            { "kind": "arrow", "from": [PANEL.0, PANEL.1 + 40.0], "to": [x + w, y + h / 2] },
        ]),
        _ => json!([]),
    }
}

#[tauri::command]
fn next_mark(app: AppHandle, state: State<'_, Spike>) -> String {
    let which = {
        let mut seen = state.seen.lock().unwrap();
        seen.mark += 1;
        seen.mark
    };
    let _ = app.emit_to("overlay", "marks", marks(which));
    ["a box on the target", "a filled mark in the menu bar", "a box and an arrow", "nothing"][which % 4].into()
}

#[tauri::command]
fn toggle_exclusion(app: AppHandle, state: State<'_, Spike>) -> Result<String, String> {
    let excluded = {
        let mut seen = state.seen.lock().unwrap();
        seen.excluded = !seen.excluded;
        seen.excluded
    };
    for label in ["overlay", "panel"] {
        window(&app, label)?.set_content_protected(excluded).map_err(|e| e.to_string())?;
    }
    Ok(if excluded { "overlay and panel are kept out of captures" } else { "overlay and panel show in captures" }.into())
}

#[tauri::command]
async fn capture(state: State<'_, Spike>) -> Result<String, String> {
    let shot = Shot::take()?;
    let path = state.out.join("manual.png");
    shot.save(&path)?;
    Ok(format!(
        "saved {}\non the box's edge: {}, inside it: {}, in the menu bar: {}",
        path.display(),
        shot.colour(ON_EDGE).1,
        shot.colour(INSIDE).1,
        shot.colour(MENU_BAR_MIDDLE).1
    ))
}

#[tauri::command]
fn quit(app: AppHandle) {
    app.exit(0);
}

fn window(app: &AppHandle, label: &str) -> Result<WebviewWindow, String> {
    app.get_webview_window(label).ok_or_else(|| format!("no {label} window"))
}

/// The main display as the `computer` tool photographs it (../../src/native.rs), and how many of
/// its pixels make a point.
struct Shot {
    image: image::RgbaImage,
    scale: (f64, f64),
}

impl Shot {
    fn take() -> Result<Self, String> {
        let monitors = xcap::Monitor::all().map_err(|e| format!("the screen can't be captured: {e}"))?;
        let main = monitors
            .iter()
            .find(|m| m.is_primary().unwrap_or(false))
            .or(monitors.first())
            .ok_or("no screen was found")?;
        let points = (
            main.width().map_err(|e| e.to_string())? as f64,
            main.height().map_err(|e| e.to_string())? as f64,
        );
        let shot = main.capture_image().map_err(|e| format!("the screen can't be captured: {e}"))?;
        let (w, h) = (shot.width(), shot.height());
        let image = image::RgbaImage::from_raw(w, h, shot.into_raw()).ok_or("the screenshot is malformed")?;
        // xcap gives a display's size in points on a Mac and in pixels elsewhere; either way this
        // is how far apart the capture's pixels are in the units the marks are in.
        Ok(Self { image, scale: (w as f64 / points.0, h as f64 / points.1) })
    }

    /// The display's size in points.
    fn points(&self) -> (f64, f64) {
        (self.image.width() as f64 / self.scale.0, self.image.height() as f64 / self.scale.1)
    }

    /// The pixel at a point, and what the spike takes it for.
    fn colour(&self, at: (i32, i32)) -> ([u8; 3], &'static str) {
        let x = ((at.0 as f64 + 0.5) * self.scale.0) as u32;
        let y = ((at.1 as f64 + 0.5) * self.scale.1) as u32;
        if x >= self.image.width() || y >= self.image.height() {
            return ([0, 0, 0], "off the screen");
        }
        let p = self.image.get_pixel(x, y).0;
        let name = match (p[0], p[1], p[2]) {
            (r, g, b) if r > 180 && b > 180 && g < 90 => "mark",
            (r, g, b) if g > 150 && r < 90 && b < 90 => "target",
            _ => "something else",
        };
        ([p[0], p[1], p[2]], name)
    }

    fn save(&self, path: &Path) -> Result<(), String> {
        self.image.save(path).map_err(|e| format!("saving {}: {e}", path.display()))
    }
}

/// A click with the left button, as the `computer` tool makes it. On the main thread, where a
/// Mac wants its input made.
fn click(app: &AppHandle, at: (i32, i32)) -> Result<(), String> {
    let (tx, rx) = mpsc::channel();
    app.run_on_main_thread(move || {
        let done = (|| -> Result<(), String> {
            let mut enigo = Enigo::new(&Settings::default()).map_err(|e| format!("no mouse: {e}"))?;
            enigo.move_mouse(at.0, at.1, Coordinate::Abs).map_err(|e| e.to_string())?;
            sleep(Duration::from_millis(120));
            enigo.button(Button::Left, Direction::Click).map_err(|e| e.to_string())
        })();
        let _ = tx.send(done);
    })
    .map_err(|e| e.to_string())?;
    let done = rx.recv_timeout(Duration::from_secs(10)).map_err(|e| e.to_string())?;
    sleep(Duration::from_millis(600));
    done
}

/// The name of the application that has the keyboard (a Mac only).
fn frontmost() -> Option<String> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let out = std::process::Command::new("sh")
        .args(["-c", "lsappinfo info -only name \"$(lsappinfo front)\""])
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// What macOS's own `screencapture` sees, which takes its pictures another way (through
/// ScreenCaptureKit on a recent macOS) than xcap does (`CGWindowListCreateImage`).
fn screencapture(path: &Path, like: &Result<Shot, String>) -> Result<Shot, String> {
    if !cfg!(target_os = "macos") {
        return Err("not a Mac".into());
    }
    let points = like.as_ref().map(|shot| shot.points()).map_err(|_| "the screen's size is unknown")?;
    let out = std::process::Command::new("screencapture")
        .arg("-x")
        .arg(path)
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    let image = image::open(path).map_err(|e| e.to_string())?.to_rgba8();
    let scale = (image.width() as f64 / points.0, image.height() as f64 / points.1);
    Ok(Shot { image, scale })
}

/// Another application in front, to see whether a click on the panel takes its place (a Mac only).
fn bring_another_app_forward() {
    if cfg!(target_os = "macos") {
        let _ = std::process::Command::new("open").args(["-a", "TextEdit"]).status();
        sleep(Duration::from_secs(4));
    }
}

fn wait_for(what: impl Fn() -> bool, secs: u64) -> bool {
    let until = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < until {
        if what() {
            return true;
        }
        sleep(Duration::from_millis(50));
    }
    what()
}

/// Draw `marks` and wait until the page says they are on the screen: how long the page took to
/// hear of them and to draw them, in milliseconds (`null` for not within 20 seconds).
fn show(app: &AppHandle, marks: Value) -> Value {
    let state = app.state::<Spike>();
    let (got, drawn) = {
        let seen = state.seen.lock().unwrap();
        (seen.got, seen.drawn)
    };
    let start = Instant::now();
    let _ = app.emit_to("overlay", "marks", marks);
    let heard = wait_for(|| state.seen.lock().unwrap().got > got, 20).then(|| start.elapsed().as_millis() as u64);
    let painted = wait_for(|| state.seen.lock().unwrap().drawn > drawn, 20).then(|| start.elapsed().as_millis() as u64);
    sleep(Duration::from_millis(500));
    json!({ "heard_ms": heard, "drawn_ms": painted })
}

fn seen(shot: &Result<Shot, String>, at: (i32, i32)) -> Value {
    match shot {
        Ok(shot) => {
            let (rgb, name) = shot.colour(at);
            json!({ "rgb": rgb, "is": name })
        }
        Err(e) => json!({ "error": e }),
    }
}

fn is(seen: &Value, name: &str) -> Value {
    match seen["is"].as_str() {
        Some(found) => json!(found == name),
        None => Value::Null,
    }
}

/// Try everything the overlay has to do, once, and say what happened. `null` for an answer means
/// it couldn't be tried (no permission, say), with the reason beside it.
fn self_test(app: &AppHandle, level: Option<isize>) -> Value {
    let state = app.state::<Spike>();
    let out = state.out.clone();
    let all_ready = wait_for(|| state.seen.lock().unwrap().ready.len() == 3, 20);
    sleep(Duration::from_millis(1500));
    let overlay = window(app, "overlay").unwrap();
    let clicks = |which: &str| {
        let seen = state.seen.lock().unwrap();
        if which == "target" { seen.target_clicks } else { seen.panel_clicks }
    };

    // 1. A box on the target: its edge shows, and the target shows through the middle of it.
    let front_at_start = frontmost();
    let first = show(app, marks(0));
    let drawn = !first["drawn_ms"].is_null();
    let shot = Shot::take();
    if let Ok(shot) = &shot {
        let _ = shot.save(&out.join("1-box.png"));
    }
    let system = screencapture(&out.join("1-box-screencapture.png"), &shot);
    let (edge, inside) = (seen(&shot, ON_EDGE), seen(&shot, INSIDE));
    let system_edge = seen(&system, ON_EDGE);
    let scale = shot.as_ref().ok().map(|s| json!([s.scale.0, s.scale.1]));

    // 2. The same, with the overlay kept out of captures: the target shows where the edge was.
    let protect = overlay.set_content_protected(true).map_err(|e| e.to_string());
    sleep(Duration::from_millis(800));
    let shot = Shot::take();
    if let Ok(shot) = &shot {
        let _ = shot.save(&out.join("2-excluded.png"));
    }
    let system = screencapture(&out.join("2-excluded-screencapture.png"), &shot);
    let edge_excluded = seen(&shot, ON_EDGE);
    let system_edge_excluded = seen(&system, ON_EDGE);
    let _ = overlay.set_content_protected(false);
    sleep(Duration::from_millis(500));

    // 3. A mark in the menu bar's strip: does the overlay draw above the menu bar?
    let second = show(app, marks(1));
    let shot = Shot::take();
    if let Ok(shot) = &shot {
        let _ = shot.save(&out.join("3-menu-bar.png"));
    }
    let menu_bar = seen(&shot, MENU_BAR_MIDDLE);
    show(app, marks(0));

    // 4. A click on the box reaches the target under the overlay; and, as a check that the
    // overlay really is there, doesn't once the overlay takes clicks itself.
    let through_click = click(app, INSIDE);
    let through = clicks("target");
    let _ = overlay.set_ignore_cursor_events(false);
    sleep(Duration::from_millis(300));
    let blocked_click = click(app, INSIDE);
    let blocked = clicks("target") - through;
    let _ = overlay.set_ignore_cursor_events(true);

    // 5. With another application in front, the panel takes a click and that application keeps
    // the keyboard.
    bring_another_app_forward();
    let front_before = frontmost();
    let panel_click = click(app, PANEL_DONE);
    let panel_clicks = clicks("panel");
    let front_after = frontmost();

    // 6. With the spike a regular application in front (its target clicked), it steps aside:
    // the other application is in front again, and the panel and the marks are still there.
    let _ = app.run_on_main_thread({
        let app = app.clone();
        move || {
            #[cfg(target_os = "macos")]
            let _ = app.set_activation_policy(tauri::ActivationPolicy::Regular);
            // As Cedar's window is when the user has just allowed the guide in it.
            if let Some(target) = app.get_webview_window("target") {
                let _ = target.show();
                let _ = target.set_focus();
            }
        }
    });
    sleep(Duration::from_millis(1500));
    let front_mine = frontmost();
    let _ = app.run_on_main_thread({
        let app = app.clone();
        move || step_aside(&app)
    });
    sleep(Duration::from_millis(1500));
    let front_aside = frontmost();
    let shot = Shot::take();
    let (panel_after, edge_after) = (
        shot.as_ref().ok().map(|s| s.colour((PANEL.0 as i32 + 300, PANEL.1 as i32 + 30)).0),
        seen(&shot, ON_EDGE),
    );

    let tried = |r: &Result<(), String>, yes: bool| match r {
        Ok(()) => json!(yes),
        Err(_) => Value::Null,
    };
    json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "level": level,
        "windows_ready": all_ready,
        "overlay_page": state.seen.lock().unwrap().overlay_geometry.clone(),
        "capture_pixels_per_point": scale,
        "answers": {
            "marks_are_drawn": drawn,
            "mark_shows_on_screen": is(&edge, "mark"),
            "overlay_is_transparent": is(&inside, "target"),
            "overlay_can_be_kept_out_of_captures": is(&edge_excluded, "target"),
            "screencapture_sees_the_mark": is(&system_edge, "mark"),
            "overlay_can_be_kept_out_of_screencapture": is(&system_edge_excluded, "target"),
            "overlay_draws_over_the_menu_bar": is(&menu_bar, "mark"),
            "panel_takes_a_click": tried(&panel_click, panel_clicks == 1),
            "panel_leaves_the_keyboard_where_it_was": match (&panel_click, &front_before, &front_after) {
                (Ok(()), Some(before), Some(after)) if !before.contains("overlay-spike") => json!(before == after),
                _ => Value::Null,
            },
            "stepping_aside_gives_the_keyboard_back": match (&front_before, &front_mine, &front_aside) {
                (Some(other), Some(mine), Some(aside)) if mine.contains("overlay-spike") => json!(other == aside),
                _ => Value::Null,
            },
            "panel_stays_when_stepping_aside": panel_after.map(|rgb| rgb == [0x1d, 0x2b, 0x22]),
            "marks_stay_when_stepping_aside": is(&edge_after, "mark"),
            "clicks_go_through_the_overlay": tried(&through_click, through == 1),
            "overlay_blocks_clicks_when_told_to": tried(&blocked_click, blocked == 0),
        },
        "details": {
            "frontmost_at_start": front_at_start,
            "drawing": [first, second],
            "on_the_box_edge": edge,
            "inside_the_box": inside,
            "on_the_box_edge_when_excluded": edge_excluded,
            "set_content_protected": protect.err(),
            "in_the_menu_bar": menu_bar,
            "screencapture_on_the_box_edge": system_edge,
            "screencapture_on_the_box_edge_when_excluded": system_edge_excluded,
            "panel_click": panel_click.err(),
            "panel_clicks": panel_clicks,
            "frontmost": { "before_panel_click": front_before, "after_panel_click": front_after,
                           "with_the_target_clicked": front_mine, "after_stepping_aside": front_aside },
            "panel_after_stepping_aside": panel_after,
            "click_through": through_click.err(),
            "target_clicks_through_overlay": through,
            "click_when_blocking": blocked_click.err(),
            "target_clicks_when_blocking": blocked,
        },
    })
}

/// Put the window above everything (the menu bar is level 24, an open menu 101) and on every
/// Space, full-screen ones included. Tauri's `always_on_top` is the floating level, 3.
#[cfg(target_os = "macos")]
fn raise(win: &WebviewWindow, level: isize) -> Result<(), String> {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    let ns_window = win.ns_window().map_err(|e| e.to_string())? as *mut AnyObject;
    // canJoinAllSpaces | stationary | ignoresCycle | fullScreenAuxiliary
    let behaviour: usize = (1 << 0) | (1 << 4) | (1 << 6) | (1 << 8);
    // SAFETY: called on the main thread (from `setup`) with the window Tauri just made, and both
    // setters take the integer types given here.
    unsafe {
        let _: () = msg_send![&*ns_window, setLevel: level];
        let _: () = msg_send![&*ns_window, setCollectionBehavior: behaviour];
        // Stays up when the application is hidden (see `step_aside`).
        let _: () = msg_send![&*ns_window, setCanHide: false];
        let _: () = msg_send![&*ns_window, setHidesOnDeactivate: false];
    }
    Ok(())
}

/// What Cedar does when a guide starts: its own window goes, it stops being a regular
/// application, and it hides itself, which hands the keyboard back to the application the user
/// was in before. The overlay and the panel stay (`setCanHide: false`).
#[cfg(target_os = "macos")]
fn step_aside(app: &AppHandle) {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    if let Some(target) = app.get_webview_window("target") {
        let _ = target.hide();
    }
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Accessory);
    // SAFETY: on the main thread; `hide:` takes the sender, which may be nil.
    unsafe {
        let ns_app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![ns_app, hide: None::<&AnyObject>];
    }
}

#[cfg(not(target_os = "macos"))]
fn step_aside(_: &AppHandle) {}

/// Make the window an `NSPanel` that doesn't activate its application when clicked, the way
/// Spotlight's and the colour picker's are. Tauri makes plain windows only, so the class is
/// changed under it (what the tauri-nspanel plugin does).
#[cfg(target_os = "macos")]
fn as_panel(win: &WebviewWindow) -> Result<(), String> {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};
    let ns_window = win.ns_window().map_err(|e| e.to_string())? as *mut AnyObject;
    let panel = AnyClass::get(c"NSPanel").ok_or("no NSPanel class")?;
    // SAFETY: on the main thread, with the window Tauri just made, which has room for an NSPanel.
    unsafe {
        // Not `AnyObject::set_class`, which refuses: Tauri's window class is 8 bytes larger than
        // NSPanel (a field of its own, which nothing reads once the class is another).
        objc2::ffi::object_setClass(ns_window, panel);
        let mask: usize = msg_send![&*ns_window, styleMask];
        // NSWindowStyleMaskNonactivatingPanel
        let _: () = msg_send![&*ns_window, setStyleMask: mask | (1 << 7)];
        let _: () = msg_send![&*ns_window, setBecomesKeyOnlyIfNeeded: true];
        // The style alone does nothing once the window exists: the window server was told what
        // kind of window this is when it was made. This (private) setter tells it again.
        let responds: bool = msg_send![&*ns_window, respondsToSelector: objc2::sel!(_setPreventsActivation:)];
        eprintln!("_setPreventsActivation: {}", if responds { "called" } else { "not there" });
        if responds {
            let _: () = msg_send![&*ns_window, _setPreventsActivation: true];
        }
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn as_panel(_: &WebviewWindow) -> Result<(), String> {
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn raise(_: &WebviewWindow, _: isize) -> Result<(), String> {
    Ok(())
}

fn build(app: &AppHandle, level: isize, nspanel: bool, throttle: bool) -> Result<(), Box<dyn std::error::Error>> {
    let monitor = app.primary_monitor()?.ok_or("no display")?;
    let size = monitor.size().to_logical::<f64>(monitor.scale_factor());
    let origin = monitor.position().to_logical::<f64>(monitor.scale_factor());

    WebviewWindowBuilder::new(app, "target", WebviewUrl::App("target.html".into()))
        .title("Target")
        .decorations(false)
        .resizable(false)
        .position(origin.x + TARGET.0, origin.y + TARGET.1)
        .inner_size(TARGET.2, TARGET.3)
        .build()?;

    // A page in a window that isn't its application's active one is slowed down by WebKit, and
    // the overlay's never is the active one.
    let policy = if throttle { BackgroundThrottlingPolicy::Suspend } else { BackgroundThrottlingPolicy::Disabled };
    let overlay = WebviewWindowBuilder::new(app, "overlay", WebviewUrl::App("overlay.html".into()))
        .title("Cedar overlay")
        .background_throttling(policy.clone())
        .transparent(true)
        .decorations(false)
        .shadow(false)
        .resizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible_on_all_workspaces(true)
        .focused(false)
        .focusable(false)
        .position(origin.x, origin.y)
        .inner_size(size.width, size.height)
        .build()?;
    overlay.set_ignore_cursor_events(true)?;
    raise(&overlay, level)?;

    let panel = WebviewWindowBuilder::new(app, "panel", WebviewUrl::App("panel.html".into()))
        .title("Cedar")
        .background_throttling(policy)
        .decorations(false)
        .resizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible_on_all_workspaces(true)
        .focused(false)
        .focusable(false)
        .position(origin.x + PANEL.0, origin.y + PANEL.1)
        .inner_size(PANEL.2, PANEL.3)
        .build()?;
    if nspanel {
        as_panel(&panel)?;
    }
    raise(&panel, level + 1)?;
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let after = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();
    let test = args.iter().any(|a| a == "--self-test");
    let nspanel = args.iter().any(|a| a == "--nspanel");
    let throttle = !args.iter().any(|a| a == "--no-throttle");
    let level: isize = after("--level").and_then(|l| l.parse().ok()).unwrap_or(1000);
    let out = PathBuf::from(after("--out").unwrap_or_else(|| "out".into()));
    std::fs::create_dir_all(&out).expect("the output folder can't be made");

    tauri::Builder::default()
        .manage(Spike { seen: Mutex::new(Seen::default()), out: out.clone() })
        .invoke_handler(tauri::generate_handler![ready, got, drawn, clicked, next_mark, toggle_exclusion, capture, quit])
        .setup(move |app| {
            // What Cedar is while its window is closed: no Dock icon, never the frontmost app
            // just for having windows up.
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            let handle = app.handle().clone();
            build(&handle, level, nspanel, throttle)?;
            std::thread::spawn(move || {
                if test {
                    let mut report = self_test(&handle, cfg!(target_os = "macos").then_some(level));
                    report["nspanel"] = json!(nspanel);
                    report["throttled"] = json!(throttle);
                    let text = serde_json::to_string_pretty(&report).unwrap();
                    println!("{text}");
                    let _ = std::fs::write(handle.state::<Spike>().out.join("report.json"), text);
                    handle.exit(0);
                } else {
                    let state = handle.state::<Spike>();
                    wait_for(|| state.seen.lock().unwrap().ready.contains("overlay"), 20);
                    let _ = handle.emit_to("overlay", "marks", marks(0));
                }
            });
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("the spike could not start");
}
