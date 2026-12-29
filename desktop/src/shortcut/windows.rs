//! The shortcut on Windows, a hot key of its own (RegisterHotKey). Windows gives one to a single
//! application, tells it when the keys go down, and not when they are let go. All of this runs on
//! the main thread.

use super::{heard, Event};
use crate::front;
use crate::summon::keys::{scan_code, Conventions, Keys, System, CMD, CTRL, OPTION, SHIFT, WINDOWS};
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::OnceLock;
use tauri::AppHandle;
use windows_sys::core::w;
use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyboardLayout, GetKeyboardLayoutList, MapVirtualKeyExW, RegisterHotKey, SendInput, ToUnicodeEx,
    UnregisterHotKey, HKL, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, MAPVK_VK_TO_CHAR, MAPVK_VSC_TO_VK_EX, MOD_ALT,
    MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, KillTimer, RegisterClassW, SetTimer, HWND_MESSAGE, WM_HOTKEY, WM_TIMER, WNDCLASSW,
};

/// The window that hears of the keys, never shown, and the app it tells.
static WINDOW: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static APP: OnceLock<AppHandle> = OnceLock::new();

/// The window's one hot key.
const HOT_KEY: i32 = 1;

/// How often to look whether the keys were let go, in milliseconds.
const LOOK: u32 = 20;

/// ToUnicodeEx leaves the keyboard as it is: an accent goes on waiting for its letter.
const CHANGE_NOTHING: u32 = 1 << 2;

/// A key that Microsoft's list of them has as unassigned.
const UNASSIGNED: u16 = 0xe8;

pub struct User32;

impl System for User32 {
    type Given = ();
    const CONVENTIONS: Conventions = WINDOWS;

    fn writes(&self, key: u32) -> Option<String> {
        // SAFETY: about the keyboard in use, and nothing but numbers.
        let sign = unsafe {
            let keyboard = GetKeyboardLayout(0);
            MapVirtualKeyExW(virtual_key(key, keyboard), MAPVK_VK_TO_CHAR, keyboard)
        };
        // The highest bit is set for an accent that waits for its letter.
        char::from_u32(sign & 0xffff).map(String::from)
    }

    /// Windows doesn't say. It refuses them, like those of another application.
    fn own(&self) -> Vec<Keys> {
        Vec::new()
    }

    fn for_writing(&self, keys: &Keys) -> bool {
        // Ctrl and Alt together are AltGr.
        if keys.held & !SHIFT != CTRL | OPTION {
            return false;
        }
        let mut down = [0u8; 256];
        down[VK_CONTROL as usize] = 0x80;
        down[VK_MENU as usize] = 0x80;
        if keys.held & SHIFT != 0 {
            down[VK_SHIFT as usize] = 0x80;
        }
        let mut keyboards = [null_mut(); 64];
        // SAFETY: no more are written than there is room for.
        let count = unsafe { GetKeyboardLayoutList(keyboards.len() as i32, keyboards.as_mut_ptr()) };
        keyboards[..count as usize].iter().any(|keyboard| {
            let mut text = [0u16; 8];
            // SAFETY: as above, and `down` has all 256 keys.
            let length = unsafe {
                ToUnicodeEx(
                    virtual_key(keys.key, *keyboard),
                    scan_code(keys.key),
                    down.as_ptr(),
                    text.as_mut_ptr(),
                    text.len() as i32,
                    CHANGE_NOTHING,
                    *keyboard,
                )
            };
            // Below zero for an accent.
            length < 0 || String::from_utf16_lossy(&text[..length as usize]).contains(|c: char| !c.is_control())
        })
    }

    fn ask(&self, keys: &Keys, _alone: bool) -> Result<(), i32> {
        let flags = [(CTRL, MOD_CONTROL), (OPTION, MOD_ALT), (SHIFT, MOD_SHIFT), (CMD, MOD_WIN)];
        let held = flags.iter().filter(|(held, _)| keys.held & held != 0).fold(MOD_NOREPEAT, |all, (_, flag)| all | flag);
        // SAFETY: on the main thread, whose window it is.
        let given = unsafe { RegisterHotKey(WINDOW.load(Ordering::Relaxed), HOT_KEY, held, virtual_key(keys.key, GetKeyboardLayout(0))) };
        if given == 0 {
            Err(last_error())
        } else {
            Ok(())
        }
    }

    fn give_back(&self, (): ()) {
        // SAFETY: as in `ask`.
        unsafe { UnregisterHotKey(WINDOW.load(Ordering::Relaxed), HOT_KEY) };
    }
}

/// The number that Windows has for the key at this place on this keyboard. It goes with what the
/// key writes, and hot keys go by it.
fn virtual_key(key: u32, keyboard: HKL) -> u32 {
    // SAFETY: about a keyboard that is set up, and nothing but numbers.
    unsafe { MapVirtualKeyExW(scan_code(key), MAPVK_VSC_TO_VK_EX, keyboard) }
}

/// Hears, from now on, of the keys that [`User32`] asked for, or says why it can't (a Windows
/// error).
pub fn listen(app: &AppHandle) -> Result<(), i32> {
    let _ = APP.set(app.clone());
    let class = w!("CedarShortcut");
    // SAFETY: on the main thread, which hands the window its messages for as long as the app runs.
    let window = unsafe {
        let program = GetModuleHandleW(null());
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(on_message), hInstance: program, lpszClassName: class, ..Default::default() });
        CreateWindowExW(0, class, null(), 0, 0, 0, 0, 0, HWND_MESSAGE, null_mut(), program, null())
    };
    WINDOW.store(window, Ordering::Relaxed);
    if window.is_null() {
        Err(last_error())
    } else {
        Ok(())
    }
}

fn last_error() -> i32 {
    // SAFETY: a number, about the call before it.
    unsafe { GetLastError() as i32 }
}

/// Has a key that no keyboard has go down with the shortcut's, or up after them. The window in
/// front hears nothing of the shortcut's own key, so Alt would be pressed and let go alone to it,
/// and that opens a window's menu. It can't go up any sooner: Windows would take the keys, still
/// held and repeating, for another press.
fn hold_unassigned(down: bool) {
    let flags = if down { 0 } else { KEYEVENTF_KEYUP };
    let key = KEYBDINPUT { wVk: UNASSIGNED, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 };
    let input = INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: key } };
    // SAFETY: one of them, of the size said.
    unsafe { SendInput(1, &input, size_of::<INPUT>() as i32) };
}

extern "system" fn on_message(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match (message, APP.get()) {
        (WM_HOTKEY, Some(app)) => {
            // The key pressed while the others are held, by its virtual number. The timer has it
            // for a name.
            let key = (lparam as usize >> 16) & 0xffff;
            // Held keys don't repeat, so this one was let go since the last time, however shortly.
            // SAFETY: on the main thread, with its own window.
            if unsafe { KillTimer(window, key) } != 0 {
                heard(app, Event::Released);
            }
            // SAFETY: as above.
            unsafe { SetTimer(window, key, LOOK, None) };
            heard(app, Event::Pressed { in_front: front::in_front(app) });
            // Not before: any key after the shortcut's can cost Cedar its right to come in front.
            hold_unassigned(true);
            0
        }
        (WM_TIMER, Some(app)) => {
            // All of them: Alt let go in the application that has the keyboard next opens its menu.
            let keys = [wparam as u16, VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN];
            // SAFETY: a number for each, which is below zero while the key is down.
            if keys.iter().all(|key| unsafe { GetAsyncKeyState(i32::from(*key)) } >= 0) {
                // SAFETY: as above.
                unsafe { KillTimer(window, wparam) };
                hold_unassigned(false);
                heard(app, Event::Released);
            }
            0
        }
        // SAFETY: the message as it came.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}
