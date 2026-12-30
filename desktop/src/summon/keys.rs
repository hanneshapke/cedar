//! The keys that summon Cedar: which ones may.
//!
//! They are written `Ctrl+Cmd+KeyC`, with the key by its place: `KeyC` is the one with the C on a
//! US keyboard, whatever it writes on this one. That is the page's name for it (`event.code`).

use std::fmt;

/// A key pressed while others are held, by macOS's numbers for them.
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
    /// macOS won't give them: another application has them to itself.
    Taken,
}

/// controlKey, optionKey, shiftKey and cmdKey (HIToolbox/Events.h).
const CTRL: u32 = 1 << 12;
const OPTION: u32 = 1 << 11;
const SHIFT: u32 = 1 << 9;
const CMD: u32 = 1 << 8;
pub const ALL_HELD: u32 = CTRL | OPTION | SHIFT | CMD;

/// The keys that are held, and what a menu calls each: NSEventModifierFlagControl and so on
/// (AppKit/NSEvent.h).
const HELD: [(&str, u32, usize); 4] =
    [("Ctrl", CTRL, 1 << 18), ("Option", OPTION, 1 << 19), ("Shift", SHIFT, 1 << 17), ("Cmd", CMD, 1 << 20)];

/// The places that may be pressed with them, kVK_ANSI_A and so on (HIToolbox/Events.h). Not Tab,
/// Escape and the like, which have a part of their own in the setting.
#[rustfmt::skip]
const PLACES: [(&str, u32); 73] = [
    ("KeyA", 0x00), ("KeyB", 0x0b), ("KeyC", 0x08), ("KeyD", 0x02), ("KeyE", 0x0e), ("KeyF", 0x03),
    ("KeyG", 0x05), ("KeyH", 0x04), ("KeyI", 0x22), ("KeyJ", 0x26), ("KeyK", 0x28), ("KeyL", 0x25),
    ("KeyM", 0x2e), ("KeyN", 0x2d), ("KeyO", 0x1f), ("KeyP", 0x23), ("KeyQ", 0x0c), ("KeyR", 0x0f),
    ("KeyS", 0x01), ("KeyT", 0x11), ("KeyU", 0x20), ("KeyV", 0x09), ("KeyW", 0x0d), ("KeyX", 0x07),
    ("KeyY", 0x10), ("KeyZ", 0x06), ("Digit1", 0x12), ("Digit2", 0x13), ("Digit3", 0x14),
    ("Digit4", 0x15), ("Digit5", 0x17), ("Digit6", 0x16), ("Digit7", 0x1a), ("Digit8", 0x1c),
    ("Digit9", 0x19), ("Digit0", 0x1d), ("Minus", 0x1b), ("Equal", 0x18), ("BracketLeft", 0x21),
    ("BracketRight", 0x1e), ("Backslash", 0x2a), ("Semicolon", 0x29), ("Quote", 0x27),
    ("Backquote", 0x32), ("Comma", 0x2b), ("Period", 0x2f), ("Slash", 0x2c),
    ("IntlBackslash", 0x0a), ("Space", 0x31), ("ArrowLeft", 0x7b), ("ArrowRight", 0x7c),
    ("ArrowDown", 0x7d), ("ArrowUp", 0x7e), ("F1", 0x7a), ("F2", 0x78), ("F3", 0x63), ("F4", 0x76),
    ("F5", 0x60), ("F6", 0x61), ("F7", 0x62), ("F8", 0x64), ("F9", 0x65), ("F10", 0x6d),
    ("F11", 0x67), ("F12", 0x6f), ("F13", 0x69), ("F14", 0x6b), ("F15", 0x71), ("F16", 0x6a),
    ("F17", 0x40), ("F18", 0x4f), ("F19", 0x50), ("F20", 0x5a),
];

/// What the Apple menu has on a Q: Lock Screen, and Log Out without a question. Menus go by the
/// letter, and macOS leaves them out of the list it gives of its own keys.
const IN_APPLE_MENU: [u32; 2] = [CTRL | CMD, OPTION | SHIFT | CMD];

impl Keys {
    pub fn parse(text: &str) -> Result<Self, Refusal> {
        let (held, key) = text.rsplit_once('+').unwrap_or(("", text));
        let is_held = |name| held.split('+').any(|held| held == name);
        let held: u32 = HELD.iter().filter(|(name, ..)| is_held(*name)).map(|(_, number, _)| number).sum();
        if (held & !SHIFT).count_ones() < 2 {
            return Err(Refusal::Few);
        }
        let place = PLACES.iter().find(|(name, _)| *name == key);
        place.map(|(_, key)| Self { held, key: *key }).ok_or(Refusal::Key)
    }

    /// Each of the keys by name, for someone to read: the last one after what it writes on their
    /// keyboard, or after its place when that is nothing one sees (`Space`, `ArrowUp`, `F5`).
    pub fn names(&self, mac: &impl MacOs) -> Vec<String> {
        let sign = mac.writes(self.key).filter(|text| !text.trim().is_empty() && !text.contains(char::is_control));
        let last = sign.map_or(self.place().to_string(), |text| match text.to_uppercase() {
            // Not ß, whose capital is two letters.
            capital if capital.chars().count() == text.chars().count() => capital,
            _ => text,
        });
        self.held().map(|(name, ..)| name.to_string()).chain([last]).collect()
    }

    /// The same for a menu, which writes them its own way: what the key writes, or the character
    /// that stands for an arrow or a function key there (NSUpArrowFunctionKey and so on), and the
    /// keys held with it.
    pub fn in_menu(&self, mac: &impl MacOs) -> (String, usize) {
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
        (key, self.held().map(|(.., flag)| flag).sum())
    }

    fn held(&self) -> impl Iterator<Item = &'static (&'static str, u32, usize)> + '_ {
        HELD.iter().filter(|(_, number, _)| self.held & number != 0)
    }

    fn place(&self) -> &'static str {
        PLACES.iter().find(|(_, number)| *number == self.key).map_or("", |(name, _)| name)
    }
}

/// The ones Cedar comes with.
impl Default for Keys {
    fn default() -> Self {
        Self::parse("Ctrl+Cmd+KeyC").expect("they are among those it takes")
    }
}

impl fmt::Display for Keys {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        for (name, ..) in self.held() {
            write!(f, "{name}+")?;
        }
        f.write_str(self.place())
    }
}

/// What is asked of macOS.
pub trait MacOs {
    /// Keys it tells Cedar of, to give back.
    type Given;

    /// What the key at this place writes with the keyboard in use.
    fn writes(&self, key: u32) -> Option<String>;

    /// The keys it uses itself, with the person's changes, as far as it says.
    fn own(&self) -> Vec<Keys>;

    /// Has it tell Cedar of each press of these keys, `alone` or along with other applications, or
    /// says why it won't (an OSStatus).
    fn ask(&self, keys: &Keys, alone: bool) -> Result<Self::Given, i32>;

    fn give_back(&self, given: Self::Given);
}

/// The keys in service.
pub struct Shortcut<M: MacOs> {
    mac: M,
    given: Option<(Keys, M::Given)>,
    /// Another application had them to itself when Cedar was given them.
    taken: bool,
}

impl<M: MacOs> Shortcut<M> {
    pub fn new(mac: M) -> Self {
        Self { mac, given: None, taken: false }
    }

    /// Has `keys` summon Cedar, in place of those that did. While another application has them to
    /// itself, Cedar doesn't hear them; it does as soon as they are let go of.
    pub fn serve(&mut self, keys: Keys) {
        self.clear();
        self.taken = self.has_an_owner(&keys);
        self.given = self.mac.ask(&keys, false).ok().map(|given| (keys, given));
    }

    /// Does as [`Self::serve`] with keys that the person chose, or says why not, and the old ones
    /// stay. macOS gives those it uses itself without a word: they are for who wants them `anyway`.
    pub fn change(&mut self, keys: Keys, anyway: bool) -> Result<(), Refusal> {
        if !anyway {
            let in_apple_menu = IN_APPLE_MENU.contains(&keys.held) && self.mac.writes(keys.key).as_deref() == Some("q");
            if in_apple_menu || self.mac.own().contains(&keys) {
                return Err(Refusal::MacOs);
            }
            let old = self.given.as_ref().map(|(keys, _)| keys.clone());
            self.clear();
            if self.has_an_owner(&keys) {
                if let Some(old) = old {
                    self.serve(old);
                }
                return Err(Refusal::Taken);
            }
        }
        self.serve(keys);
        Ok(())
    }

    /// Whether an application has `keys` to itself, and gets every press. macOS gives them to
    /// others all the same, without a word, but not to another one alone: asking for that, for a
    /// moment, tells. Cedar must not have them then, or is refused on its own account.
    fn has_an_owner(&self, keys: &Keys) -> bool {
        self.mac.ask(keys, true).map(|alone| self.mac.give_back(alone)).is_err()
    }

    /// Gives the keys back: nothing summons Cedar any more.
    pub fn clear(&mut self) {
        if let Some((_, given)) = self.given.take() {
            self.mac.give_back(given);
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
            self.given.borrow().iter().map(Keys::to_string).collect()
        }
    }

    impl MacOs for &Mac {
        type Given = Keys;

        fn writes(&self, key: u32) -> Option<String> {
            self.keyboard.iter().find(|(name, _)| keys(&format!("Ctrl+Cmd+{name}")).key == key).map(|(_, text)| text.to_string())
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
            assert_eq!(Keys::parse(keys).map(|keys| keys.to_string()), Ok(keys.to_string()));
        }
        assert_eq!(Keys::default(), keys("Ctrl+Cmd+KeyC"));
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
