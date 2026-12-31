//! Summoning Cedar with a shortcut: what each press of it does. Only the rules: they are told what
//! the keys and the page did, what the app sees and what time it is, and answer with what to do.
//! They know neither the keyboard nor the window (see shortcut.rs, window.rs and front.rs), so
//! their tests run on any system. Only a Mac and Windows have the shortcut.
#![cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]

pub mod keys;

use std::time::{Duration, Instant};

/// What happened to the keys of the shortcut, or to the page in the window.
pub enum Event {
    /// The keys went down, with Cedar in front (its window up, and the keyboard its own) or not.
    Pressed { in_front: bool },
    /// They were let go.
    Released,
    /// Another page takes the window's place, or the same one anew.
    PageLoads,
    /// The page says that it can be told of a summons, with the window up or not.
    PageReady { up: bool },
    /// The page shows the shortcut's setting from now on, or no longer.
    Setting { shown: bool },
}

/// What the app does about it.
#[derive(Debug, PartialEq)]
pub enum Action {
    /// Bring the window up, with the keyboard.
    Come,
    /// Tell the page in it that it was summoned.
    TellPage,
    /// Put the window away, and give the keyboard back to the application it came from.
    Leave,
    /// See whether another application has the keys to itself now, by asking for them anew.
    Check,
}

/// A press this soon after another that has no end is that one, repeating: held keys can be set to
/// wait almost as long before they do. Later it is a new one, and the end was never heard.
const REPEAT: Duration = Duration::from_secs(2);

/// How soon after Cedar was brought up it may not be seen in front yet. It counts as there.
const ARRIVAL: Duration = Duration::from_secs(1);

/// How long after a summons a page that was still loading is told of it. Later, the person has
/// moved on, and a page that is never ready is that of a Cedar from before it could be told.
const PATIENCE: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct Rules {
    /// When the keys last went down, or repeated, until they are let go.
    down: Option<Instant>,
    /// When a press last brought Cedar up, until one puts it away.
    came: Option<Instant>,
    /// The keys went down with Cedar in front, or on its way there: letting them go puts it away.
    leaving: bool,
    /// The page can be told of a summons.
    page_ready: bool,
    /// The page shows the shortcut's setting, where a press is tried: it never puts Cedar away.
    setting: bool,
    /// The summons that the page, still loading then, is yet to be told of.
    untold: Option<Instant>,
}

impl Rules {
    /// What to do about it, in that order: a press brings Cedar up as the keys go down, and puts
    /// it away as they are let go.
    pub fn on(&mut self, event: Event, now: Instant) -> Vec<Action> {
        let within = |since: Option<Instant>, limit| since.is_some_and(|then| now.duration_since(then) < limit);
        match event {
            Event::Pressed { in_front } => {
                let repeats = within(self.down, REPEAT);
                self.down = Some(now);
                if repeats {
                    return vec![];
                }
                self.leaving = !self.setting && (in_front || within(self.came, ARRIVAL));
                if self.leaving {
                    self.untold = None;
                    return vec![];
                }
                self.came = Some(now);
                if self.page_ready {
                    vec![Action::Come, Action::TellPage]
                } else {
                    self.untold = Some(now);
                    vec![Action::Come]
                }
            }
            Event::Released => {
                self.down = None;
                if !std::mem::take(&mut self.leaving) {
                    return vec![];
                }
                self.came = None;
                vec![Action::Leave]
            }
            Event::PageLoads => {
                self.page_ready = false;
                self.setting = false;
                vec![]
            }
            Event::Setting { shown } => {
                self.setting = shown;
                if shown && !within(self.down, REPEAT) {
                    vec![Action::Check]
                } else {
                    vec![]
                }
            }
            Event::PageReady { up } => {
                self.page_ready = true;
                // Now or never: with the window away, the summons is forgotten.
                let untold = self.untold.take();
                if up && within(untold, PATIENCE) {
                    vec![Action::TellPage]
                } else {
                    vec![]
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AWAY: Event = Event::Pressed { in_front: false };
    const IN_FRONT: Event = Event::Pressed { in_front: true };
    const READY: Event = Event::PageReady { up: true };

    /// The rules, with a clock in milliseconds.
    struct Summon {
        rules: Rules,
        start: Instant,
    }

    impl Summon {
        fn new() -> Self {
            Self { rules: Rules::default(), start: Instant::now() }
        }

        fn at(&mut self, ms: u64, event: Event) -> Vec<Action> {
            self.rules.on(event, self.start + Duration::from_millis(ms))
        }
    }

    #[test]
    fn a_press_brings_cedar_up_at_once_and_the_next_one_puts_it_away_when_let_go() {
        let mut summon = Summon::new();
        assert_eq!(summon.at(0, AWAY), [Action::Come], "as the keys go down");
        assert_eq!(summon.at(90, Event::Released), []);
        assert_eq!(summon.at(5000, IN_FRONT), [], "not before they are let go");
        assert_eq!(summon.at(8000, Event::Released), [Action::Leave], "however long it lasted");
        assert_eq!(summon.at(12_000, AWAY), [Action::Come]);
    }

    #[test]
    fn keys_held_down_that_repeat_are_one_press() {
        // From the usual wait before a held key repeats to the longest one can set.
        for wait in [400, 1800] {
            let mut summon = Summon::new();
            assert_eq!(summon.at(0, AWAY), [Action::Come]);
            for ms in (wait..3000).step_by(80) {
                assert_eq!(summon.at(ms, IN_FRONT), []);
            }
            assert_eq!(summon.at(3000, Event::Released), [], "the press that brought it up");
        }
    }

    /// macOS takes a moment to say that Cedar is in front.
    #[test]
    fn a_second_press_puts_cedar_away_while_it_is_still_on_its_way() {
        let mut summon = Summon::new();
        assert_eq!(summon.at(0, AWAY), [Action::Come]);
        assert_eq!(summon.at(60, Event::Released), []);
        assert_eq!(summon.at(120, AWAY), []);
        assert_eq!(summon.at(180, Event::Released), [Action::Leave]);
        assert_eq!(summon.at(240, AWAY), [Action::Come], "and a third brings it back");
    }

    #[test]
    fn a_press_whose_end_was_never_heard_does_not_stop_the_next_one() {
        let mut summon = Summon::new();
        assert_eq!(summon.at(0, AWAY), [Action::Come]);
        assert_eq!(summon.at(6000, IN_FRONT), []);
        assert_eq!(summon.at(6090, Event::Released), [Action::Leave]);
        assert_eq!(summon.at(6200, Event::Released), [], "an end without a press is nothing");
        assert_eq!(summon.at(10_000, AWAY), [Action::Come]);
        assert_eq!(summon.at(20_000, AWAY), [Action::Come], "another application came in front");
    }

    #[test]
    fn the_page_is_told_when_a_press_brings_cedar_up_and_not_when_one_puts_it_away() {
        let mut summon = Summon::new();
        assert_eq!(summon.at(0, READY), []);
        assert_eq!(summon.at(1000, AWAY), [Action::Come, Action::TellPage]);
        assert_eq!(summon.at(1090, Event::Released), []);
        assert_eq!(summon.at(2000, IN_FRONT), []);
        assert_eq!(summon.at(2090, Event::Released), [Action::Leave]);
        assert_eq!(summon.at(3000, AWAY), [Action::Come, Action::TellPage]);
    }

    #[test]
    fn a_page_that_is_still_loading_is_told_once_it_is_ready() {
        let mut summon = Summon::new();
        assert_eq!(summon.at(0, AWAY), [Action::Come]);
        assert_eq!(summon.at(90, Event::Released), []);
        assert_eq!(summon.at(9900, READY), [Action::TellPage]);
        assert_eq!(summon.at(9950, READY), [], "only once");
    }

    #[test]
    fn a_page_that_takes_longer_than_ten_seconds_is_not_told() {
        let mut summon = Summon::new();
        assert_eq!(summon.at(0, AWAY), [Action::Come]);
        assert_eq!(summon.at(90, Event::Released), []);
        assert_eq!(summon.at(10_100, READY), []);
        assert_eq!(summon.at(20_000, AWAY), [Action::Come, Action::TellPage], "of the next summons, it is");
    }

    #[test]
    fn a_page_that_is_ready_only_after_cedar_was_put_away_is_not_told() {
        let mut summon = Summon::new();
        assert_eq!(summon.at(0, AWAY), [Action::Come]);
        assert_eq!(summon.at(90, Event::Released), []);
        assert_eq!(summon.at(1500, IN_FRONT), []);
        assert_eq!(summon.at(1590, Event::Released), [Action::Leave]);
        assert_eq!(summon.at(3000, READY), []);
    }

    #[test]
    fn a_page_that_is_ready_while_the_keys_that_put_cedar_away_are_down_is_not_told() {
        let mut summon = Summon::new();
        assert_eq!(summon.at(0, AWAY), [Action::Come]);
        assert_eq!(summon.at(90, Event::Released), []);
        assert_eq!(summon.at(1500, IN_FRONT), []);
        assert_eq!(summon.at(1550, READY), []);
        assert_eq!(summon.at(1590, Event::Released), [Action::Leave]);
    }

    /// Closed with its red button, say, or hidden with Cmd+H.
    #[test]
    fn a_page_that_is_ready_while_the_window_is_not_up_is_not_told() {
        let mut summon = Summon::new();
        assert_eq!(summon.at(0, AWAY), [Action::Come]);
        assert_eq!(summon.at(90, Event::Released), []);
        assert_eq!(summon.at(3000, Event::PageReady { up: false }), []);
        assert_eq!(summon.at(5000, AWAY), [Action::Come, Action::TellPage], "of the next summons, it is");
    }

    #[test]
    fn a_press_never_puts_cedar_away_while_the_page_shows_the_shortcuts_setting() {
        let mut summon = Summon::new();
        assert_eq!(summon.at(0, READY), []);
        assert_eq!(summon.at(500, Event::Setting { shown: true }), [Action::Check]);
        for ms in [1000, 1200, 5000] {
            assert_eq!(summon.at(ms, IN_FRONT), [Action::Come, Action::TellPage], "it shows that one arrived");
            assert_eq!(summon.at(ms + 90, Event::Released), []);
        }
        assert_eq!(summon.at(6000, Event::Setting { shown: false }), []);
        assert_eq!(summon.at(7000, IN_FRONT), []);
        assert_eq!(summon.at(7090, Event::Released), [Action::Leave]);
    }

    /// A check gives the keys back for a moment: macOS would never say that they are let go.
    #[test]
    fn the_setting_has_the_keys_checked_unless_they_are_down() {
        let mut summon = Summon::new();
        assert_eq!(summon.at(0, Event::Setting { shown: true }), [Action::Check]);
        assert_eq!(summon.at(5000, AWAY), [Action::Come]);
        assert_eq!(summon.at(5030, Event::Setting { shown: true }), [], "Cedar is in front again");
        assert_eq!(summon.at(5090, Event::Released), []);
        assert_eq!(summon.at(5500, IN_FRONT), [Action::Come], "the next press is one more");
        assert_eq!(summon.at(5590, Event::Released), []);
        assert_eq!(summon.at(9000, Event::Setting { shown: true }), [Action::Check]);
    }

    #[test]
    fn a_page_loaded_anew_shows_no_setting() {
        let mut summon = Summon::new();
        assert_eq!(summon.at(0, READY), []);
        assert_eq!(summon.at(500, Event::Setting { shown: true }), [Action::Check]);
        assert_eq!(summon.at(1000, Event::PageLoads), []);
        assert_eq!(summon.at(1500, READY), []);
        assert_eq!(summon.at(3000, IN_FRONT), []);
        assert_eq!(summon.at(3090, Event::Released), [Action::Leave]);
    }

    #[test]
    fn a_page_that_never_says_it_is_ready_like_an_older_cedars_is_not_told() {
        let mut summon = Summon::new();
        assert_eq!(summon.at(0, READY), []);
        assert_eq!(summon.at(1000, Event::PageLoads), [], "the older Cedar's, on another computer");
        for ms in [5000, 60_000] {
            assert_eq!(summon.at(ms, AWAY), [Action::Come]);
            assert_eq!(summon.at(ms + 90, Event::Released), []);
            assert_eq!(summon.at(ms + 30_000, IN_FRONT), []);
            assert_eq!(summon.at(ms + 30_090, Event::Released), [Action::Leave]);
        }
    }
}
