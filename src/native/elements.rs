//! What is on the screen to press or type into, as the system's accessibility interface
//! describes it: the frontmost application's menu bar and the window that has the keyboard. A
//! model that reads a screenshot guesses where a button is; with this list it can name the
//! button, and its box comes from the system (see [`crate::computer::Element`]).
//!
//! Each entry is `{role, label, x, y, width, height}` in the units the mouse is moved in, from
//! the main display's top left corner. On a Mac this is the Accessibility API, which the
//! permission the mouse and keyboard need (Accessibility) also covers. Elsewhere the list is
//! empty for now.

use serde_json::Value;

/// The elements on a screen of `screen`, at most `max` of them; empty when they can't be read.
pub fn on_screen(screen: (u32, u32), max: usize) -> Vec<Value> {
    #[cfg(target_os = "macos")]
    {
        mac::on_screen(screen, max)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (screen, max);
        Vec::new()
    }
}

/// What an accessibility role is called for the model, or `None` for one that is not listed
/// (text, pictures, groups and the like).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn role_name(role: &str) -> Option<&'static str> {
    Some(match role {
        "AXButton" => "button",
        "AXMenuBarItem" => "menu bar item",
        "AXMenuItem" => "menu item",
        "AXMenuButton" => "menu button",
        "AXPopUpButton" => "pop-up button",
        "AXCheckBox" => "checkbox",
        "AXRadioButton" => "radio button",
        "AXTextField" => "text field",
        "AXTextArea" => "text area",
        "AXComboBox" => "combo box",
        "AXLink" => "link",
        "AXSlider" => "slider",
        "AXIncrementor" => "stepper",
        "AXDisclosureTriangle" => "disclosure triangle",
        "AXColorWell" => "color well",
        "AXRow" => "row",
        "AXCell" => "cell",
        _ => return None,
    })
}

/// A label as it is listed: on one line, without what surrounds it, and not too long.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn tidy(label: &str) -> String {
    label.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect()
}

#[cfg(target_os = "macos")]
mod mac {
    use super::{role_name, tidy};
    use serde_json::{json, Value};
    use std::collections::VecDeque;
    use std::ffi::{c_char, c_void, CStr};
    use std::time::{Duration, Instant};

    type Ref = *const c_void;

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct Pair {
        a: f64,
        b: f64,
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(cf: Ref);
        fn CFRetain(cf: Ref) -> Ref;
        fn CFGetTypeID(cf: Ref) -> usize;
        fn CFStringGetTypeID() -> usize;
        fn CFArrayGetTypeID() -> usize;
        fn CFBooleanGetTypeID() -> usize;
        fn CFBooleanGetValue(boolean: Ref) -> u8;
        fn CFArrayGetCount(array: Ref) -> isize;
        fn CFArrayGetValueAtIndex(array: Ref, index: isize) -> Ref;
        fn CFStringCreateWithBytes(alloc: Ref, bytes: *const u8, len: isize, encoding: u32, external: u8) -> Ref;
        fn CFStringGetLength(string: Ref) -> isize;
        fn CFStringGetCString(string: Ref, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
    }

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> u8;
        fn AXUIElementCreateSystemWide() -> Ref;
        fn AXUIElementCreateApplication(pid: i32) -> Ref;
        fn AXUIElementCopyAttributeValue(element: Ref, attribute: Ref, value: *mut Ref) -> i32;
        fn AXUIElementSetMessagingTimeout(element: Ref, seconds: f32) -> i32;
        fn AXValueGetTypeID() -> usize;
        fn AXValueGetValue(value: Ref, kind: u32, out: *mut c_void) -> u8;
    }

    const UTF8: u32 = 0x0800_0100;
    /// `kAXValueCGPointType` and `kAXValueCGSizeType`.
    const POINT: u32 = 1;
    const SIZE: u32 = 2;
    /// A label longer than this (a document's text, say) is not read.
    const MAX_LABEL_UNITS: isize = 200;
    /// How much of an application is looked through, and for how long: a web page can hold
    /// thousands of elements, and an application that is busy answers slowly.
    const MAX_VISITED: usize = 2500;
    const MAX_DEPTH: usize = 40;
    const BUDGET: Duration = Duration::from_millis(1500);

    // TRACE-TEMP
    fn trace(what: &str) {
        if std::env::var_os("CEDAR_AX_TRACE").is_some() {
            eprintln!("AX {what}");
        }
    }

    /// A Core Foundation object this code owns one reference to. Never made of a null
    /// reference (so `then`, not `then_some`, which would make and drop one): releasing null
    /// stops the process.
    struct Cf(Ref);

    impl Drop for Cf {
        fn drop(&mut self) {
            // SAFETY: `self.0` is non-null (see the constructors) and this is the reference
            // they took.
            trace("release");
            unsafe { CFRelease(self.0) }
        }
    }

    impl Cf {
        fn string(text: &str) -> Option<Cf> {
            // SAFETY: the bytes are valid for `len`, and a null allocator is the default one.
            let made = unsafe { CFStringCreateWithBytes(std::ptr::null(), text.as_ptr(), text.len() as isize, UTF8, 0) };
            (!made.is_null()).then(|| Cf(made))
        }

        /// The value of the attribute `name`, if the element has one.
        fn attribute(&self, name: &str) -> Option<Cf> {
            trace(&format!("attribute {name} of type {}", unsafe { CFGetTypeID(self.0) }));
            let name = Cf::string(name)?;
            let mut value: Ref = std::ptr::null();
            // SAFETY: both are live objects of the types the call takes; on success `value` is
            // a reference this code owns.
            let error = unsafe { AXUIElementCopyAttributeValue(self.0, name.0, &mut value) };
            trace(&format!("-> {error} {}", value.is_null()));
            (error == 0 && !value.is_null()).then(|| Cf(value))
        }

        fn is(&self, type_id: usize) -> bool {
            // SAFETY: a live object.
            unsafe { CFGetTypeID(self.0) == type_id }
        }

        fn text(&self) -> Option<String> {
            // SAFETY: checked to be a string before it is read as one; the buffer is as long as
            // the call is told.
            unsafe {
                if !self.is(CFStringGetTypeID()) {
                    return None;
                }
                trace("text");
                let units = CFStringGetLength(self.0);
                if units == 0 || units > MAX_LABEL_UNITS {
                    return None;
                }
                let mut buffer = vec![0 as c_char; units as usize * 4 + 1];
                if CFStringGetCString(self.0, buffer.as_mut_ptr(), buffer.len() as isize, UTF8) == 0 {
                    return None;
                }
                Some(CStr::from_ptr(buffer.as_ptr()).to_string_lossy().into_owned())
            }
        }

        fn truth(&self) -> bool {
            // SAFETY: checked to be a boolean before it is read as one.
            unsafe { self.is(CFBooleanGetTypeID()) && CFBooleanGetValue(self.0) != 0 }
        }

        fn pair(&self, kind: u32) -> Option<Pair> {
            trace("pair");
            let mut pair = Pair::default();
            // SAFETY: checked to be an AXValue; `pair` has the layout of a CGPoint and a CGSize
            // (two doubles), and the call says whether it wrote one of `kind`.
            let read = unsafe {
                self.is(AXValueGetTypeID()) && AXValueGetValue(self.0, kind, (&mut pair as *mut Pair).cast()) != 0
            };
            read.then_some(pair)
        }

        /// The members of an array, each with a reference of its own.
        fn members(&self) -> Vec<Cf> {
            // SAFETY: checked to be an array; each member is retained before the array is let go.
            unsafe {
                if !self.is(CFArrayGetTypeID()) {
                    return Vec::new();
                }
                trace(&format!("members {}", CFArrayGetCount(self.0)));
                (0..CFArrayGetCount(self.0))
                    .map(|i| CFArrayGetValueAtIndex(self.0, i))
                    .filter(|member| !member.is_null())
                    .map(|member| Cf(CFRetain(member)))
                    .collect()
            }
        }

        fn string_attribute(&self, name: &str) -> Option<String> {
            self.attribute(name)?.text().map(|t| tidy(&t)).filter(|t| !t.is_empty())
        }

        fn children(&self) -> Vec<Cf> {
            self.attribute("AXChildren").map(|c| c.members()).unwrap_or_default()
        }

        /// Where the element is: left, top, width, height.
        fn frame(&self) -> Option<(f64, f64, f64, f64)> {
            let at = self.attribute("AXPosition")?.pair(POINT)?;
            let size = self.attribute("AXSize")?.pair(SIZE)?;
            Some((at.a, at.b, size.a, size.b))
        }

        /// What the element is called: its title, else its description, else what it holds or
        /// would hold, else the first text inside it (a row of a list has only that).
        fn label(&self, role: &str) -> String {
            let own = ["AXTitle", "AXDescription", "AXPlaceholderValue", "AXValue", "AXHelp"]
                .iter()
                .find_map(|name| self.string_attribute(name));
            if let Some(own) = own {
                return own;
            }
            if !matches!(role, "AXRow" | "AXCell" | "AXButton" | "AXLink" | "AXRadioButton") {
                return String::new();
            }
            let mut queue: VecDeque<(Cf, usize)> = self.children().into_iter().map(|c| (c, 1)).collect();
            let mut looked = 0;
            while let Some((child, depth)) = queue.pop_front() {
                looked += 1;
                if looked > 12 {
                    break;
                }
                if child.string_attribute("AXRole").as_deref() == Some("AXStaticText") {
                    if let Some(text) = child.string_attribute("AXValue").or_else(|| child.string_attribute("AXTitle")) {
                        return text;
                    }
                }
                if depth < 3 {
                    queue.extend(child.children().into_iter().map(|c| (c, depth + 1)));
                }
            }
            String::new()
        }
    }

    /// The application that has the keyboard.
    fn frontmost() -> Option<Cf> {
        // SAFETY: takes nothing and returns a reference this code owns.
        let system = unsafe { AXUIElementCreateSystemWide() };
        if system.is_null() {
            return None;
        }
        trace("system");
        let system = Cf(system);
        if let Some(app) = system.attribute("AXFocusedApplication") {
            return Some(app);
        }
        // The system-wide element doesn't always say; the launch services do.
        trace("asking lsappinfo");
        let out = std::process::Command::new("sh")
            .args(["-c", "lsappinfo info -only pid \"$(lsappinfo front)\""])
            .output()
            .ok()?;
        let said = String::from_utf8_lossy(&out.stdout);
        trace(&format!("front said {said:?}"));
        let pid: i32 = said.trim().rsplit('=').next()?.trim().parse().ok().filter(|pid| *pid > 0)?;
        trace(&format!("create {pid}"));
        // SAFETY: any pid may be asked about; the reference is this code's.
        let app = unsafe { AXUIElementCreateApplication(pid) };
        trace("created");
        (!app.is_null()).then(|| Cf(app))
    }

    pub fn on_screen(screen: (u32, u32), max: usize) -> Vec<Value> {
        // SAFETY: takes nothing. Without the permission every call below would fail anyway;
        // this one doesn't put a dialog on the screen.
        if unsafe { AXIsProcessTrusted() } == 0 {
            return Vec::new();
        }
        let Some(app) = frontmost() else {
            return Vec::new();
        };
        // SAFETY: a live element. An application that hangs then costs a second, not six.
        trace("timeout");
        unsafe { AXUIElementSetMessagingTimeout(app.0, 1.0) };
        trace("timeout set");
        let until = Instant::now() + BUDGET;
        let mut found = Vec::new();
        let mut visited = 0;
        let (width, height) = (f64::from(screen.0), f64::from(screen.1));
        let on_screen = |(x, y, w, h): (f64, f64, f64, f64)| x >= 0.0 && y >= 0.0 && w >= 4.0 && h >= 4.0 && x + w <= width && y + h <= height;

        // The menu bar: its items, and the items of a menu that is open.
        if let Some(bar) = app.attribute("AXMenuBar") {
            let mut queue: VecDeque<(Cf, usize)> = bar.children().into_iter().map(|c| (c, 1)).collect();
            walk(&mut queue, None, &on_screen, true, until, &mut visited, max, &mut found);
        }
        // The window that has the keyboard, inside its own frame: what is scrolled out of
        // sight has a place too, but not one that can be pointed at.
        let window = app.attribute("AXFocusedWindow").or_else(|| app.attribute("AXMainWindow"));
        if let Some(window) = window {
            let frame = window.frame();
            let mut queue: VecDeque<(Cf, usize)> = window.children().into_iter().map(|c| (c, 1)).collect();
            walk(&mut queue, frame, &on_screen, false, until, &mut visited, max, &mut found);
        }
        found
    }

    /// Go through `queue` breadth first, listing what `role_name` knows. In a menu bar
    /// (`menus`), a menu's items are only looked at while the menu is open.
    #[allow(clippy::too_many_arguments)]
    fn walk(
        queue: &mut VecDeque<(Cf, usize)>,
        within: Option<(f64, f64, f64, f64)>,
        on_screen: &dyn Fn((f64, f64, f64, f64)) -> bool,
        menus: bool,
        until: Instant,
        visited: &mut usize,
        max: usize,
        found: &mut Vec<Value>,
    ) {
        while let Some((element, depth)) = queue.pop_front() {
            *visited += 1;
            if found.len() >= max || *visited > MAX_VISITED || Instant::now() > until {
                return;
            }
            let role = element.string_attribute("AXRole").unwrap_or_default();
            let frame = element.frame();
            let visible = frame.is_some_and(|f| {
                let (cx, cy) = (f.0 + f.2 / 2.0, f.1 + f.3 / 2.0);
                on_screen(f) && within.is_none_or(|w| cx >= w.0 && cy >= w.1 && cx <= w.0 + w.2 && cy <= w.1 + w.3)
            });
            let mut listed = false;
            if let (Some(name), Some(frame), true) = (role_name(&role), frame, visible) {
                let enabled = element.attribute("AXEnabled").is_none_or(|e| e.truth());
                let label = element.label(&role);
                let takes_text = matches!(role.as_str(), "AXTextField" | "AXTextArea" | "AXComboBox");
                if enabled && (!label.is_empty() || takes_text) {
                    found.push(json!({ "role": name, "label": label,
                                       "x": frame.0.round() as i64, "y": frame.1.round() as i64,
                                       "width": frame.2.round() as i64, "height": frame.3.round() as i64 }));
                    listed = true;
                }
            }
            // A closed menu's items have places too, and are not on the screen.
            let closed_menu = menus && role == "AXMenuBarItem" && !element.attribute("AXSelected").is_some_and(|s| s.truth());
            // What a button or a link holds is the button; a row's cells are the row.
            let leaf = listed && !matches!(role.as_str(), "AXMenuBarItem" | "AXMenuItem" | "AXCell");
            if depth < MAX_DEPTH && !closed_menu && !leaf {
                queue.extend(element.children().into_iter().map(|c| (c, depth + 1)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_are_named_for_the_model_and_text_is_left_out() {
        assert_eq!(role_name("AXMenuBarItem"), Some("menu bar item"));
        assert_eq!(role_name("AXTextField"), Some("text field"));
        assert_eq!(role_name("AXStaticText"), None);
        assert_eq!(role_name("AXGroup"), None);
        assert_eq!(tidy("  Save\n as…  "), "Save as…");
        assert_eq!(tidy(&"x".repeat(200)).chars().count(), 80);
    }

    /// On a Mac with something in front, and Accessibility allowed for the terminal:
    /// `cargo test --features native-computer --lib what_is_in_front -- --ignored --nocapture`.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "reads the screen of the Mac it runs on"]
    fn what_is_in_front_is_listed() {
        let found = on_screen((10_000, 10_000), 60);
        println!("ELEMENTS {} {}", found.len(), serde_json::Value::from(found.clone()));
        assert!(found.iter().all(|e| e["role"].is_string() && e["width"].as_i64() >= Some(4)));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn other_systems_list_nothing_yet() {
        assert!(on_screen((1280, 800), 120).is_empty());
    }
}
