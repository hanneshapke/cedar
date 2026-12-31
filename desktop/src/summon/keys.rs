//! The keys that summon Cedar: which ones may.
//!
//! They are written `Ctrl+Cmd+KeyC`, or `Win+Alt+KeyC` on Windows, with the key by its place:
//! `KeyC` is the one with the C on a US keyboard, whatever it writes on this one. That is the
//! page's name for it (`event.code`). Option is Alt on Windows, and Cmd the Windows key; either
//! name will do on both.

/// A key pressed while others are held, by macOS's numbers for them, on Windows too.
#[derive(Clone, Debug, PartialEq)]
pub struct Keys {
    pub held: u32,
    pub key: u32,
}

/// Why some keys can't summon Cedar.
#[derive(Debug, PartialEq)]
pub enum Refusal {
    /// Fewer than two of Ctrl, Option and Cmd: they write, or are the applications' own.
    Few,
    /// The key pressed with them is none of [`PLACES`].
    Key,
    /// macOS uses them itself, and Cedar may never hear of them.
    MacOs,
    /// They write something on one of the person's keyboards.
    Writes,
    /// The system won't give them: another application has them to itself, or Windows.
    Taken,
}

/// controlKey, optionKey, shiftKey and cmdKey (HIToolbox/Events.h).
pub const CTRL: u32 = 1 << 12;
pub const OPTION: u32 = 1 << 11;
pub const SHIFT: u32 = 1 << 9;
pub const CMD: u32 = 1 << 8;
#[cfg(target_os = "macos")]
pub const ALL_HELD: u32 = CTRL | OPTION | SHIFT | CMD;

/// What sets a system apart from the other, as to keys.
pub struct Conventions {
    /// Its names for the keys that are held, in the order it writes them.
    held: [(&'static str, u32); 4],
    /// The shortcut that Cedar comes with.
    default: &'static str,
    /// What is held with a Q in a menu that is always there, and that it leaves out of the list it
    /// gives of its own keys. Menus go by the letter.
    with_q: &'static [u32],
}

pub const MAC: Conventions = Conventions {
    held: [("Ctrl", CTRL), ("Option", OPTION), ("Shift", SHIFT), ("Cmd", CMD)],
    default: "Ctrl+Cmd+KeyC",
    // In the Apple menu: Lock Screen, and Log Out without a question.
    with_q: &[CTRL | CMD, OPTION | SHIFT | CMD],
};

pub const WINDOWS: Conventions = Conventions {
    held: [("Win", CMD), ("Ctrl", CTRL), ("Alt", OPTION), ("Shift", SHIFT)],
    default: "Win+Alt+KeyC",
    with_q: &[],
};

/// The places that may be pressed with them, each with macOS's number, kVK_ANSI_A and so on
/// (HIToolbox/Events.h), and the scan code by which Windows knows it. Not Tab, Escape and the like,
/// which have a part of their own in the setting.
#[rustfmt::skip]
const PLACES: [(&str, u32, u32); 73] = [
    ("KeyA", 0x00, 0x1e), ("KeyB", 0x0b, 0x30), ("KeyC", 0x08, 0x2e), ("KeyD", 0x02, 0x20),
    ("KeyE", 0x0e, 0x12), ("KeyF", 0x03, 0x21), ("KeyG", 0x05, 0x22), ("KeyH", 0x04, 0x23),
    ("KeyI", 0x22, 0x17), ("KeyJ", 0x26, 0x24), ("KeyK", 0x28, 0x25), ("KeyL", 0x25, 0x26),
    ("KeyM", 0x2e, 0x32), ("KeyN", 0x2d, 0x31), ("KeyO", 0x1f, 0x18), ("KeyP", 0x23, 0x19),
    ("KeyQ", 0x0c, 0x10), ("KeyR", 0x0f, 0x13), ("KeyS", 0x01, 0x1f), ("KeyT", 0x11, 0x14),
    ("KeyU", 0x20, 0x16), ("KeyV", 0x09, 0x2f), ("KeyW", 0x0d, 0x11), ("KeyX", 0x07, 0x2d),
    ("KeyY", 0x10, 0x15), ("KeyZ", 0x06, 0x2c), ("Digit1", 0x12, 0x02), ("Digit2", 0x13, 0x03),
    ("Digit3", 0x14, 0x04), ("Digit4", 0x15, 0x05), ("Digit5", 0x17, 0x06), ("Digit6", 0x16, 0x07),
    ("Digit7", 0x1a, 0x08), ("Digit8", 0x1c, 0x09), ("Digit9", 0x19, 0x0a), ("Digit0", 0x1d, 0x0b),
    ("Minus", 0x1b, 0x0c), ("Equal", 0x18, 0x0d), ("BracketLeft", 0x21, 0x1a),
    ("BracketRight", 0x1e, 0x1b), ("Backslash", 0x2a, 0x2b), ("Semicolon", 0x29, 0x27),
    ("Quote", 0x27, 0x28), ("Backquote", 0x32, 0x29), ("Comma", 0x2b, 0x33), ("Period", 0x2f, 0x34),
    ("Slash", 0x2c, 0x35), ("IntlBackslash", 0x0a, 0x56), ("Space", 0x31, 0x39),
    ("ArrowLeft", 0x7b, 0xe04b), ("ArrowRight", 0x7c, 0xe04d), ("ArrowDown", 0x7d, 0xe050),
    ("ArrowUp", 0x7e, 0xe048), ("F1", 0x7a, 0x3b), ("F2", 0x78, 0x3c), ("F3", 0x63, 0x3d),
    ("F4", 0x76, 0x3e), ("F5", 0x60, 0x3f), ("F6", 0x61, 0x40), ("F7", 0x62, 0x41), ("F8", 0x64, 0x42),
    ("F9", 0x65, 0x43), ("F10", 0x6d, 0x44), ("F11", 0x67, 0x57), ("F12", 0x6f, 0x58),
    ("F13", 0x69, 0x64), ("F14", 0x6b, 0x65), ("F15", 0x71, 0x66), ("F16", 0x6a, 0x67),
    ("F17", 0x40, 0x68), ("F18", 0x4f, 0x69), ("F19", 0x50, 0x6a), ("F20", 0x5a, 0x6b),
];

impl Keys {
    pub fn parse(text: &str) -> Result<Self, Refusal> {
        let (held, key) = text.rsplit_once('+').unwrap_or(("", text));
        let is_held = |name| held.split('+').any(|held| held == name);
        let names = MAC.held.into_iter().chain(WINDOWS.held);
        let held = names.filter(|(name, _)| is_held(*name)).fold(0, |held, (_, number)| held | number);
        if (held & !SHIFT).count_ones() < 2 {
            return Err(Refusal::Few);
        }
        let place = PLACES.iter().find(|(name, ..)| *name == key);
        place.map(|(_, key, _)| Self { held, key: *key }).ok_or(Refusal::Key)
    }

    /// The keys that were chosen, or the ones Cedar comes with.
    pub fn chosen<S: System>(text: &str) -> Self {
        Self::parse(text).or_else(|_| Self::parse(S::CONVENTIONS.default)).expect("they are among those it takes")
    }

    /// As [`Self::parse`] takes them, with the system's own names.
    pub fn written<S: System>(&self) -> String {
        self.held::<S>().chain([self.place()]).collect::<Vec<_>>().join("+")
    }

    /// Each of the keys by name, for someone to read: the last one after what it writes on their
    /// keyboard, or after its place when that is nothing one sees (`Space`, `ArrowUp`, `F5`).
    pub fn names<S: System>(&self, system: &S) -> Vec<String> {
        let sign = system.writes(self.key).filter(|text| !text.trim().is_empty() && !text.contains(char::is_control));
        let last = sign.map_or(self.place().to_string(), |text| match text.to_uppercase() {
            // Not ß, whose capital is two letters.
            capital if capital.chars().count() == text.chars().count() => capital,
            _ => text,
        });
        self.held::<S>().map(str::to_string).chain([last]).collect()
    }

    /// The same for a Mac's menu, which writes them its own way: what the key writes, or the
    /// character that stands for an arrow or a function key there (NSUpArrowFunctionKey and so
    /// on), and the keys held with it.
    #[cfg(any(target_os = "macos", test))]
    pub fn in_menu(&self, mac: &impl System) -> (String, usize) {
        /// NSEventModifierFlagControl and so on (AppKit/NSEvent.h).
        const FLAGS: [(u32, usize); 4] = [(CTRL, 1 << 18), (OPTION, 1 << 19), (SHIFT, 1 << 17), (CMD, 1 << 20)];
        let place = self.place();
        let stands_for = match place {
            "ArrowUp" => Some(0xf700),
            "ArrowDown" => Some(0xf701),
            "ArrowLeft" => Some(0xf702),
            "ArrowRight" => Some(0xf703),
            _ => place.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()).map(|n| 0xf703 + n),
        };
        let key = match stands_for.and_then(char::from_u32) {
            Some(character) => character.to_string(),
            None => mac.writes(self.key).unwrap_or_default(),
        };
        (key, FLAGS.iter().filter(|(number, _)| self.held & number != 0).map(|(_, flag)| flag).sum())
    }

    fn held<S: System>(&self) -> impl Iterator<Item = &'static str> + '_ {
        S::CONVENTIONS.held.into_iter().filter(|(_, number)| self.held & number != 0).map(|(name, _)| name)
    }

    fn place(&self) -> &'static str {
        PLACES.iter().find(|(_, number, _)| *number == self.key).map_or("", |(name, ..)| name)
    }
}

/// The scan code of the key at this place, 0xe0 first where a keyboard sends that before it.
#[cfg(windows)]
pub fn scan_code(key: u32) -> u32 {
    PLACES.iter().find(|(_, number, _)| *number == key).map_or(0, |(.., scan_code)| *scan_code)
}

/// What is asked of macOS, or of Windows.
pub trait System {
    /// Keys it tells Cedar of, to give back.
    type Given;

    const CONVENTIONS: Conventions;

    /// What the key at this place writes with the keyboard in use.
    fn writes(&self, key: u32) -> Option<String>;

    /// The keys it uses itself, with the person's changes, as far as it says.
    fn own(&self) -> Vec<Keys>;

    /// Whether these keys write something on one of the keyboards that the person has set up. None
    /// do on a Mac, where Ctrl or Cmd is held with them.
    fn for_writing(&self, _keys: &Keys) -> bool {
        false
    }

    /// Has it tell Cedar of each press of these keys, `alone` or along with other applications,
    /// which Windows never does, or says why it won't (an OSStatus, or a Windows error).
    fn ask(&self, keys: &Keys, alone: bool) -> Result<Self::Given, i32>;

    fn give_back(&self, given: Self::Given);
}

/// The keys in service.
pub struct Shortcut<S: System> {
    system: S,
    given: Option<(Keys, S::Given)>,
    /// Another application had them to itself when Cedar was given them.
    taken: bool,
}

impl<S: System> Shortcut<S> {
    pub fn new(system: S) -> Self {
        Self { system, given: None, taken: false }
    }

    /// Has `keys` summon Cedar, in place of those that did. While another application has them to
    /// itself, Cedar doesn't hear them. On a Mac it does as soon as they are let go of; on Windows
    /// it has to ask again.
    pub fn serve(&mut self, keys: Keys) {
        self.clear();
        self.taken = !self.gives(&keys, true);
        self.given = self.system.ask(&keys, false).ok().map(|given| (keys, given));
    }

    /// Does as [`Self::serve`] with keys that the person chose, or says why not, and the old ones
    /// stay. macOS gives those it uses itself without a word: they are for who wants them `anyway`.
    /// Windows gives neither its own nor those of another application to anyone.
    pub fn change(&mut self, keys: Keys, anyway: bool) -> Result<(), Refusal> {
        if !anyway {
            let in_apple_menu = S::CONVENTIONS.with_q.contains(&keys.held) && self.system.writes(keys.key).as_deref() == Some("q");
            if in_apple_menu || self.system.own().contains(&keys) {
                return Err(Refusal::MacOs);
            }
            if self.system.for_writing(&keys) {
                return Err(Refusal::Writes);
            }
        }
        let old = self.given.as_ref().map(|(keys, _)| keys.clone());
        self.clear();
        if !self.gives(&keys, !anyway) {
            if let Some(old) = old {
                self.serve(old);
            }
            return Err(Refusal::Taken);
        }
        self.serve(keys);
        Ok(())
    }

    /// Whether the system gives `keys`, `alone` or not. While an application has them to itself, and
    /// gets every press, macOS gives them to others all the same, without a word, but not to
    /// another one alone: asking for that, for a moment, tells. Cedar must not have them then, or
    /// is refused on its own account.
    fn gives(&self, keys: &Keys, alone: bool) -> bool {
        self.system.ask(keys, alone).map(|given| self.system.give_back(given)).is_ok()
    }

    /// Gives the keys back: nothing summons Cedar any more.
    pub fn clear(&mut self) {
        if let Some((_, given)) = self.given.take() {
            self.system.give_back(given);
        }
    }

    /// The keys that summon Cedar, as far as it can tell: it was given them, and no other
    /// application had them to itself then.
    pub fn heard(&self) -> Option<&Keys> {
        self.given.as_ref().filter(|_| !self.taken).map(|(keys, _)| keys)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn keys(text: &str) -> Keys {
        Keys::parse(text).unwrap()
    }

    /// What some keys were seen to write on a French keyboard, and one of a German one.
    const FRENCH: [(&str, &str); 7] = [
        ("KeyA", "q"),
        ("KeyC", "c"),
        ("KeyQ", "a"),
        ("Digit2", "é"),
        ("Space", " "),
        ("ArrowUp", "\u{1e}"),
        ("F5", "\u{10}"),
    ];
    const GERMAN: [(&str, &str); 1] = [("Minus", "ß")];

    /// What the key at this place writes on such a keyboard.
    fn on(keyboard: &[(&str, &str)], key: u32) -> Option<String> {
        keyboard.iter().find(|(name, _)| keys(&format!("Ctrl+Cmd+{name}")).key == key).map(|(_, text)| text.to_string())
    }

    /// A Mac, with its keyboard, the keys it uses itself, those it or another application has to
    /// itself, and those it tells Cedar of.
    #[derive(Default)]
    struct Mac {
        keyboard: Vec<(&'static str, &'static str)>,
        own: Vec<Keys>,
        elsewhere: RefCell<Vec<Keys>>,
        given: RefCell<Vec<Keys>>,
    }

    impl Mac {
        fn tells_of(&self) -> Vec<String> {
            self.given.borrow().iter().map(Keys::written::<&Mac>).collect()
        }
    }

    impl System for &Mac {
        type Given = Keys;
        const CONVENTIONS: Conventions = MAC;

        fn writes(&self, key: u32) -> Option<String> {
            on(&self.keyboard, key)
        }

        fn own(&self) -> Vec<Keys> {
            self.own.clone()
        }

        fn ask(&self, keys: &Keys, alone: bool) -> Result<Keys, i32> {
            // As a Mac was seen to answer. Cedar's own stand in the way too.
            if alone && (self.elsewhere.borrow().contains(keys) || self.given.borrow().contains(keys)) {
                return Err(-9878); // eventHotKeyExistsErr
            }
            self.given.borrow_mut().push(keys.clone());
            Ok(keys.clone())
        }

        fn give_back(&self, given: Keys) {
            let mut all = self.given.borrow_mut();
            let at = all.iter().position(|keys| *keys == given).expect("they were given");
            all.remove(at);
        }
    }

    /// Windows, with the keyboard in use, the keys that write on one that is set up, those that it
    /// or another application has, and those it tells Cedar of.
    #[derive(Default)]
    struct Windows {
        keyboard: Vec<(&'static str, &'static str)>,
        writing: Vec<Keys>,
        elsewhere: Vec<Keys>,
        given: RefCell<Vec<Keys>>,
    }

    impl Windows {
        fn tells_of(&self) -> Vec<String> {
            self.given.borrow().iter().map(Keys::written::<&Windows>).collect()
        }
    }

    impl System for &Windows {
        type Given = Keys;
        const CONVENTIONS: Conventions = WINDOWS;

        fn writes(&self, key: u32) -> Option<String> {
            on(&self.keyboard, key)
        }

        fn own(&self) -> Vec<Keys> {
            Vec::new()
        }

        fn for_writing(&self, keys: &Keys) -> bool {
            self.writing.contains(keys)
        }

        fn ask(&self, keys: &Keys, _alone: bool) -> Result<Keys, i32> {
            // It gives them to one application only, whatever is asked.
            if self.elsewhere.contains(keys) || self.given.borrow().contains(keys) {
                return Err(1409); // ERROR_HOTKEY_ALREADY_REGISTERED
            }
            self.given.borrow_mut().push(keys.clone());
            Ok(keys.clone())
        }

        fn give_back(&self, given: Keys) {
            self.given.borrow_mut().retain(|keys| *keys != given);
        }
    }

    #[test]
    fn windows_has_names_of_its_own_for_the_keys_held_and_another_shortcut_to_begin_with() {
        let windows = Windows { keyboard: FRENCH.to_vec(), ..Windows::default() };
        let first = Keys::chosen::<&Windows>("");
        assert_eq!(first.names(&&windows), ["Win", "Alt", "C"]);
        assert_eq!(first.written::<&Windows>(), "Win+Alt+KeyC");
        let all = keys("Win+Ctrl+Alt+Shift+Space");
        assert_eq!(all.names(&&windows), ["Win", "Ctrl", "Alt", "Shift", "Space"]);
        // The page writes them as on a Mac, whichever computer it is on.
        assert_eq!(keys("Ctrl+Option+Shift+Cmd+Space"), all);
        assert_eq!(Keys::chosen::<&Windows>("Ctrl+Alt+Digit2").names(&&windows), ["Ctrl", "Alt", "É"]);
    }

    /// It keeps its own, and those of other applications, from everyone else.
    #[test]
    fn keys_windows_does_not_give_are_refused_however_much_they_are_wanted() {
        let windows = Windows { elsewhere: vec![keys("Win+Alt+KeyD")], ..Windows::default() };
        let mut shortcut = Shortcut::new(&windows);
        shortcut.serve(keys("Win+Alt+KeyC"));
        for anyway in [false, true] {
            assert_eq!(shortcut.change(keys("Win+Alt+KeyD"), anyway), Err(Refusal::Taken), "anyway: {anyway}");
            assert_eq!(windows.tells_of(), ["Win+Alt+KeyC"], "anyway: {anyway}");
            assert_eq!(shortcut.heard(), Some(&keys("Win+Alt+KeyC")), "anyway: {anyway}");
        }
        shortcut.serve(keys("Win+Alt+KeyD"));
        assert_eq!(shortcut.heard(), None, "as when Cedar starts and they are gone");
    }

    /// Ctrl and Alt together are AltGr: with the C, they write ć on a Polish keyboard.
    #[test]
    fn keys_that_write_on_a_keyboard_of_the_persons_are_refused_unless_they_are_wanted_anyway() {
        let windows = Windows { writing: vec![keys("Ctrl+Alt+KeyC")], ..Windows::default() };
        let mut shortcut = Shortcut::new(&windows);
        shortcut.serve(keys("Win+Alt+KeyC"));
        assert_eq!(shortcut.change(keys("Ctrl+Alt+KeyC"), false), Err(Refusal::Writes));
        assert_eq!(windows.tells_of(), ["Win+Alt+KeyC"]);
        assert_eq!(shortcut.change(keys("Ctrl+Alt+KeyC"), true), Ok(()));
        assert_eq!(windows.tells_of(), ["Ctrl+Alt+KeyC"]);
    }

    #[test]
    fn new_keys_take_the_place_of_the_old_ones_which_go_back_to_the_other_applications() {
        let mac = Mac::default();
        let mut shortcut = Shortcut::new(&mac);
        shortcut.serve(keys("Ctrl+Cmd+KeyC"));
        assert_eq!(mac.tells_of(), ["Ctrl+Cmd+KeyC"]);
        assert_eq!(shortcut.change(keys("Ctrl+Option+Space"), false), Ok(()));
        assert_eq!(mac.tells_of(), ["Ctrl+Option+Space"]);
        assert_eq!(shortcut.heard(), Some(&keys("Ctrl+Option+Space")));
        shortcut.clear();
        assert!(mac.tells_of().is_empty());
        assert_eq!(shortcut.heard(), None);
    }

    #[test]
    fn the_keys_in_service_can_be_chosen_again() {
        let mac = Mac::default();
        let mut shortcut = Shortcut::new(&mac);
        for _ in 0..2 {
            assert_eq!(shortcut.change(keys("Ctrl+Cmd+KeyC"), false), Ok(()));
            assert_eq!(mac.tells_of(), ["Ctrl+Cmd+KeyC"]);
        }
    }

    #[test]
    fn keys_another_application_has_to_itself_are_refused_and_the_old_ones_stay() {
        let mac = Mac::default();
        mac.elsewhere.borrow_mut().push(keys("Ctrl+Option+Space"));
        let mut shortcut = Shortcut::new(&mac);
        shortcut.serve(keys("Ctrl+Cmd+KeyC"));
        assert_eq!(shortcut.change(keys("Ctrl+Option+Space"), false), Err(Refusal::Taken));
        assert_eq!(mac.tells_of(), ["Ctrl+Cmd+KeyC"]);
        assert_eq!(shortcut.heard(), Some(&keys("Ctrl+Cmd+KeyC")));
    }

    /// Another application can have them to itself after Cedar was given them, and gets every press.
    #[test]
    fn cedar_hears_its_keys_again_once_the_application_that_took_them_lets_go() {
        let mac = Mac::default();
        let mut shortcut = Shortcut::new(&mac);
        shortcut.serve(keys("Ctrl+Cmd+KeyC"));
        mac.elsewhere.borrow_mut().push(keys("Ctrl+Cmd+KeyC"));
        shortcut.serve(keys("Ctrl+Cmd+KeyC"));
        assert_eq!(shortcut.heard(), None);
        assert_eq!(mac.tells_of(), ["Ctrl+Cmd+KeyC"], "as soon as it can");
        mac.elsewhere.borrow_mut().clear();
        shortcut.serve(keys("Ctrl+Cmd+KeyC"));
        assert_eq!(shortcut.heard(), Some(&keys("Ctrl+Cmd+KeyC")));
    }

    #[test]
    fn keys_macos_uses_itself_are_refused_unless_they_are_wanted_anyway() {
        let mac = Mac { own: vec![keys("Ctrl+Option+Space"), keys("Ctrl+Option+ArrowUp")], ..Mac::default() };
        mac.elsewhere.borrow_mut().push(keys("Ctrl+Option+ArrowUp"));
        let mut shortcut = Shortcut::new(&mac);
        shortcut.serve(keys("Ctrl+Cmd+KeyC"));
        assert_eq!(shortcut.change(keys("Ctrl+Option+Space"), false), Err(Refusal::MacOs));
        assert_eq!(mac.tells_of(), ["Ctrl+Cmd+KeyC"]);
        assert_eq!(shortcut.change(keys("Ctrl+Option+Space"), true), Ok(()));
        assert_eq!(shortcut.heard(), Some(&keys("Ctrl+Option+Space")));
        assert_eq!(shortcut.change(keys("Ctrl+Option+ArrowUp"), true), Ok(()));
        assert_eq!(mac.tells_of(), ["Ctrl+Option+ArrowUp"]);
        assert_eq!(shortcut.heard(), None, "macOS has these to itself");
    }

    /// They are in the Apple menu, which macOS leaves out of its list. Menus go by the letter.
    #[test]
    fn keys_that_lock_the_screen_or_log_out_are_refused_too() {
        let french = Mac { keyboard: FRENCH.to_vec(), ..Mac::default() };
        let mut shortcut = Shortcut::new(&french);
        for writes_q in ["Ctrl+Cmd+KeyA", "Option+Shift+Cmd+KeyA"] {
            assert_eq!(shortcut.change(keys(writes_q), false), Err(Refusal::MacOs), "{writes_q}");
        }
        for free in ["Ctrl+Cmd+KeyQ", "Option+Shift+Cmd+KeyQ", "Ctrl+Option+KeyA"] {
            assert_eq!(shortcut.change(keys(free), false), Ok(()), "{free}");
        }
        let windows = Windows { keyboard: FRENCH.to_vec(), ..Windows::default() };
        assert_eq!(Shortcut::new(&windows).change(keys("Win+Ctrl+KeyA"), false), Ok(()), "it has no such menu");
    }

    #[test]
    fn a_key_is_named_after_what_it_writes_on_the_keyboard_in_use() {
        let french = Mac { keyboard: FRENCH.to_vec(), ..Mac::default() };
        let shown = |text| keys(text).names(&&french).join("+");
        assert_eq!(shown("Ctrl+Cmd+KeyC"), "Ctrl+Cmd+C");
        assert_eq!(shown("Ctrl+Cmd+KeyQ"), "Ctrl+Cmd+A");
        assert_eq!(shown("Ctrl+Option+Shift+Cmd+Digit2"), "Ctrl+Option+Shift+Cmd+É");
        for as_it_is in ["Ctrl+Option+Space", "Option+Cmd+ArrowUp", "Ctrl+Cmd+F5"] {
            assert_eq!(shown(as_it_is), as_it_is, "it writes nothing that shows");
        }
        let german = Mac { keyboard: GERMAN.to_vec(), ..Mac::default() };
        assert_eq!(keys("Ctrl+Cmd+Minus").names(&&german), ["Ctrl", "Cmd", "ß"], "not SS");
    }

    #[test]
    fn a_menu_shows_what_the_key_writes_too() {
        // NSEventModifierFlagShift and so on, and NSUpArrowFunctionKey and the like (NSEvent.h).
        let (shift, ctrl, option, cmd) = (1 << 17, 1 << 18, 1 << 19, 1 << 20);
        let french = Mac { keyboard: FRENCH.to_vec(), ..Mac::default() };
        for (text, key, held) in [
            ("Ctrl+Cmd+KeyQ", "a", ctrl | cmd),
            ("Option+Shift+Cmd+Digit2", "é", option | shift | cmd),
            ("Ctrl+Option+Space", " ", ctrl | option),
            ("Ctrl+Option+ArrowUp", "\u{f700}", ctrl | option),
            ("Ctrl+Option+ArrowRight", "\u{f703}", ctrl | option),
            ("Ctrl+Cmd+F1", "\u{f704}", ctrl | cmd),
            ("Ctrl+Cmd+F20", "\u{f717}", ctrl | cmd),
        ] {
            assert_eq!(keys(text).in_menu(&&french), (key.to_string(), held), "{text}");
        }
    }

    #[test]
    fn it_takes_two_of_ctrl_option_and_cmd() {
        for keys in ["Ctrl+Cmd+KeyC", "Ctrl+Option+Space", "Option+Shift+Cmd+F5", "Ctrl+Option+Cmd+Digit1"] {
            assert_eq!(Keys::parse(keys).map(|keys| keys.written::<&Mac>()), Ok(keys.to_string()));
        }
        assert_eq!(Keys::chosen::<&Mac>(""), keys("Ctrl+Cmd+KeyC"));
        // They write, or are the applications' own.
        for keys in ["KeyC", "Shift+KeyC", "Option+KeyC", "Cmd+KeyC", "Shift+Cmd+KeyC", "Ctrl+Space", "Shift+F5"] {
            assert_eq!(Keys::parse(keys), Err(Refusal::Few), "{keys}");
        }
    }

    #[test]
    fn it_takes_a_letter_a_digit_a_sign_space_an_arrow_or_a_function_key_with_them() {
        for key in ["KeyZ", "Digit0", "Semicolon", "IntlBackslash", "Space", "ArrowUp", "F1", "F20"] {
            assert!(Keys::parse(&format!("Ctrl+Cmd+{key}")).is_ok(), "{key}");
        }
        for key in ["Escape", "Tab", "Enter", "Numpad1", "CapsLock", ""] {
            assert_eq!(Keys::parse(&format!("Ctrl+Cmd+{key}")), Err(Refusal::Key), "{key}");
        }
    }
}
