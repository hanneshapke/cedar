'use strict';

// Cedar summoned with a keyboard shortcut, from any application (desktop/src/summon.rs). The
// desktop app brings its window up and tells the page with a `cedar-summon` event; the page
// readies itself for what the person came to type. Every UI loads this file.
//
// A page that is still loading would miss the event, so the page says when it is ready
// (summon/ready) and the app holds the event back until then. Both only with an app that can be
// summoned, which says so with `window.__CEDAR_DESKTOP_SUMMON__`.
//
// Where the person is in the middle of something, a summons moves nothing, not even the cursor.
// Most of that is seen from here: a dialog that is open, a form written in. What else would be
// lost with an element (a recording, a text Cedar wrote) its page marks with `data-unsaved`.

const cedarSummon = (() => {
  const original = new WeakMap(); // a field written in -> what it held before, null for a choice

  /** What matches and is on the page now. */
  const shown = (selector) => [...document.querySelectorAll(selector)].filter((e) => e.getClientRects().length);

  /** Whether a form still holds something the person wrote or chose. Once it is sent, its fields are off. */
  const wrote = () => shown('input:enabled, textarea:enabled, select:enabled')
    .some((field) => original.has(field) && original.get(field) !== field.value);

  const busy = () => shown('dialog[open], .cedar-setup, [data-unsaved]').length > 0 || wrote();

  /**
   * The page is ready: from now on a summons calls `onSummon()`, unless the person is busy. What
   * is written in the form of `box`, the message box, doesn't count: `onSummon()` has to keep it.
   * Nor does a search.
   */
  function start(box, onSummon) {
    if (window.__CEDAR_DESKTOP_SUMMON__ !== true) return;
    const note = (field, value) => {
      if (field.form !== box.form && field.type !== 'search' && !original.has(field)) original.set(field, value);
    };
    document.addEventListener('beforeinput', ({ target }) => note(target, target.value));
    // What is chosen outside a form applies at once: nothing to lose.
    document.addEventListener('change', ({ target }) => { if (target.form) note(target, null); });
    window.addEventListener('cedar-summon', () => { if (!busy()) onSummon(); });
    const ready = () => cedarAskApp('/__cedar-app/summon/ready', { onceLoaded: true });
    ready();
    // Back on this page, the web view shows it as it was left, and doesn't run this again.
    window.addEventListener('pageshow', ({ persisted }) => { if (persisted) ready(); });
  }

  return { start };
})();
