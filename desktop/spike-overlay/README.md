# Overlay spike

A throwaway, not part of the app. It answers what "show me how" (guide mode) needs from a Mac
before the overlay is built into `desktop/`: can a Tauri window cover the display, be seen
through and clicked through, draw above the menu bar, stay out of screenshots, and can a small
panel take a click without taking the keyboard from the application the user works in?

    cargo run                                        three windows, to try by hand
    cargo run -- --no-throttle --nspanel             the same, set up the way the findings recommend
    cargo run -- --self-test --no-throttle --nspanel tries everything itself, prints a report, quits

The self-test needs the two permissions the `computer` tool needs (Screen Recording and
Accessibility) for the terminal it is started from. The green window stands in for the user's
application, the dark one is the panel, and the marks are magenta. `--level N` sets the overlay's
window level (default 1000) and `--out DIR` where `report.json` and the captures go.

## What was found

The self-test ran on GitHub's macOS runners, 15.8.3 and 26.7.3, both Apple Silicon, 24 reports in
all (December 2026). Nobody has looked at it on a real screen yet.

| Question | Answer |
| --- | --- |
| A transparent window over the whole display | Works. It needs Tauri's `macos-private-api` feature and `"macOSPrivateApi": true`, so no Mac App Store. |
| Clicks go through it to the application under it | Works, with `set_ignore_cursor_events(true)`; with `false` it takes them, so marks could be made clickable later. |
| Marks land where they were asked for | Works. A mark given in screen points is found at that point in the screenshot the `computer` tool takes. |
| It draws above the menu bar | Only at a raised window level. Tauri's `always_on_top` (level 3) draws under the menu bar; level 1000, set with `setLevel:`, draws over it. |
| It can be kept out of screenshots | Works, with `set_content_protected(true)`, for both xcap (what `src/native.rs` uses) and macOS's own `screencapture`. See the failure below. |
| The panel takes a click | Works. |
| The panel leaves the keyboard with the user's application | Not as Tauri makes it: `focusable(false)` still makes Cedar the frontmost application. It works once the window's class is changed to `NSPanel`, the non-activating style is set, and the private `_setPreventsActivation:` is called (`as_panel` in `src/main.rs`); 4 of 4 on both systems. |

## What went wrong, and what is not known

- **Two of 17 reports on macOS 15 were bad, and it did not happen again.** In one the overlay
  stayed in the screenshots after `set_content_protected(true)` and the panel missed its click; in
  the other the marks were not drawn within five seconds. Both were started right after another
  copy of the spike ended. Eleven later runs were clean. So guide mode should not depend on
  exclusion (it clears the marks before it looks, and can hide the panel), and should wait for
  the page to say a mark is drawn, which the spike's `drawn` call already does.
- **`--no-throttle` made no difference that was measured** (marks were drawn in about 0.1 s either
  way). It is cheap and aimed at the bad run above, so keep it.
- **Changing the window's class is a hack.** Tauri's window class is 8 bytes larger than
  `NSPanel`, which objc2's checked `set_class` refuses, so the spike calls the runtime directly.
  The tauri-nspanel plugin does the same more carefully and is the better thing to build on.
- **Not tried:** a Retina display (the runners have one pixel per point), more than one display,
  a full-screen application or another Space, an open menu under the overlay, and an Intel Mac.
  These take a minute by hand with `cargo run`.
