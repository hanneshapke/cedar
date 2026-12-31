'use strict';

// The Shortcut page of Settings: the keyboard shortcut that brings Cedar up from any application.
// Only in the desktop app that has one, whichever computer the chat is on: the shortcut is the
// app's, which keeps it, hears it, and decides which keys may be one. The page asks, and shows what
// the app answers with a `cedar-shortcut` event (see desktop/src/shortcut.rs for both). The first
// one comes unasked, for the list of pages.
//
// While this is in view, a press of the shortcut shows here and doesn't put Cedar away. So the app
// hears when it comes into view, and when it no longer is.

(() => {
  let state = { on: true, keys: [], heard: true }; // what the app last said
  let section = null;     // the page, as Settings last rendered it
  let shown = false;      // whether the app takes it to be in view
  let listening = false;  // the next keys pressed are the new shortcut
  let offered = '';       // the keys the app refused, but gives when they are wanted all the same
  let said = '';          // what came of the last thing that happened here
  let presses = 0;        // how many presses of the shortcut that was, in a row
  let draw = () => {};

  const WINDOWS = /^Win/.test(navigator.platform);

  /** A text, with what this system and the keys that are held are called. */
  const tr = (key, vars) => cedarI18n.t(key, {
    ctrl: names(['Ctrl']),
    ...(WINDOWS ? { system: 'Windows', option: 'Alt', cmd: 'Win' } : { system: 'macOS', option: 'Option', cmd: 'Cmd' }),
    ...vars,
  });

  function el(tag, className, text) {
    const e = document.createElement(tag);
    if (className) e.className = className;
    if (text !== undefined) e.textContent = text;
    return e;
  }

  /** Whether the app this page is in has a shortcut to summon it. */
  const available = () => window.__CEDAR_DESKTOP_SUMMON__ === true;

  const ask = (what) => cedarAskApp(`/__cedar-app/shortcut/${what}`);

  /** The keys for someone to read. The app names each after what it writes; those that write
   *  nothing (Shift, Space, an arrow) have a name in the person's language. So has Ctrl, but not
   *  on a Mac. */
  const names = (keys) => keys.map((key) => {
    const name = cedarI18n.t(`summon.key.${key}`);
    return name === `summon.key.${key}` || (key === 'Ctrl' && !WINDOWS) ? key : name;
  }).join('+');

  /** Something happened: `text` says what came of it, and `offer` which keys can be had anyway. */
  function say(text, offer = '') {
    said = text;
    offered = offer;
    presses = 0;
    draw();
  }

  /** Asks for these keys, as summon/keys.rs writes them on a Mac; `anyway`, though they have
   *  another use. */
  function want(keys, anyway = false) {
    say('');
    ask(`keys?value=${encodeURIComponent(keys)}${anyway ? '&anyway=1' : ''}`);
  }

  /** The button that takes the next keys pressed for the shortcut. */
  function changeButton() {
    const button = el('button', 'copy-btn', tr('summon.change'));
    button.type = 'button';
    const listen = (on) => { listening = on; say(on ? '' : tr('summon.same')); };
    button.addEventListener('click', () => { button.focus(); listen(!listening); });
    button.addEventListener('blur', () => { listening = false; draw(); });
    button.addEventListener('keydown', (e) => {
      if (!listening || (e.key === 'Tab' && !e.ctrlKey && !e.metaKey)) return; // Tab moves on, as ever
      e.preventDefault();
      e.stopPropagation();
      // The one without a name comes from the app, when it hears the shortcut on Windows.
      if (e.repeat || ['Control', 'Alt', 'AltGraph', 'Shift', 'Meta', 'Unidentified'].includes(e.key)) return;
      // Windows takes AltGr for Ctrl and Alt. Where the two write something, a browser tells of it
      // alone.
      const altGr = WINDOWS && e.getModifierState('AltGraph');
      const held = [(e.ctrlKey || altGr) && 'Ctrl', (e.altKey || altGr) && 'Option', e.shiftKey && 'Shift', e.metaKey && 'Cmd'].filter(Boolean);
      if (e.key === 'Escape' && !held.length) listen(false);
      else want([...held, e.code].join('+'));
    });
    return button;
  }

  /** Tells the app when this comes into view, and when it is gone: another page of Settings shows,
   *  or none, or the lock screen is over them. `again`, also while it stays in view. */
  function look(again = false) {
    const now = section?.getClientRects().length > 0 && !document.querySelector('.cedar-lock[open]');
    if (now !== shown) {
      shown = now;
      listening = false;
      say('');
    } else if (!now || !again) {
      return;
    }
    ask(now ? 'show' : 'hide');
  }

  const watch = new ResizeObserver(() => look()); // out of view, it has no size

  /** Puts a text into a live region, which is read out when it changes. */
  const tell = (region, text) => { if (region.textContent !== text) region.textContent = text; };

  function render(page) {
    section = page;
    const card = el('div', 'cedar-set-integration');
    const main = el('div', 'cedar-set-integration-main');
    const side = el('div', 'cedar-set-integration-side');
    const keys = el('span', 'cedar-summon-keys');
    // Two regions, so that neither is read out again when only the other changes.
    const status = el('small');
    const news = el('span');
    const prompt = el('span');
    for (const region of [news, prompt]) region.setAttribute('role', 'status');
    status.append(news, ' ', prompt);
    main.append(el('strong', '', tr('summon.label')), keys, status);
    const change = changeButton();
    const anyway = el('button', 'copy-btn', tr('summon.anyway'));
    anyway.type = 'button';
    anyway.addEventListener('click', () => want(offered, true));
    const turn = el('button', 'cedar-set-switch');
    turn.type = 'button';
    turn.setAttribute('role', 'switch');
    turn.setAttribute('aria-label', tr('summon.label'));
    turn.addEventListener('click', () => { say(''); ask(state.on ? 'off' : 'on'); });
    // WebKit gives the cursor to no button that is clicked, and takes it from the one that has it.
    side.addEventListener('mousedown', (e) => e.preventDefault());
    side.append(change, anyway, turn);
    card.append(main, side);
    const notes = el('ul', 'cedar-voice-notes');
    notes.append(el('li', '', tr('summon.note.try')), el('li', '', tr(WINDOWS ? 'summon.note.kept.pc' : 'summon.note.kept')));
    section.replaceChildren(card, notes);

    draw = () => {
      keys.textContent = names(state.keys);
      keys.classList.toggle('off', !state.on);
      const stands = !state.on ? tr('summon.off') : state.heard ? '' : tr('summon.unheard', { keys: names(state.keys) });
      tell(news, said || stands);
      tell(prompt, listening ? tr('summon.listening') : '');
      change.setAttribute('aria-pressed', String(listening));
      if (!offered && document.activeElement === anyway) change.focus(); // it goes, the focus stays here
      anyway.hidden = !offered;
      turn.setAttribute('aria-checked', String(state.on));
    };
    listening = false;
    say('');
    watch.disconnect();
    watch.observe(section);
  }

  window.addEventListener('cedar-shortcut', ({ detail }) => {
    state = detail;
    const { asked } = detail;
    if (!asked) {
      draw();
    } else if (asked.refused) {
      // Windows refuses its own keys like those of an application.
      const why = asked.refused === 'taken' && WINDOWS ? 'windows' : asked.refused;
      say(tr(`summon.refused.${why}`, { keys: names(asked.keys) }), ['macos', 'writes'].includes(why) ? asked.value : '');
    } else {
      listening = false;
      say(state.heard ? tr('summon.changed') : '');
    }
    cedarSettingsShell.refresh('shortcut');
  });
  window.addEventListener('cedar-summon', () => {
    listening = false; // these keys are the shortcut already
    const count = presses + 1;
    say(tr('summon.heard', { count }));
    presses = count;
  });
  // The lock screen takes the focus when it comes, and Settings when the app's menu opens it again,
  // on another page maybe.
  document.addEventListener('focusin', () => look());
  // Back in Cedar, the application that had the keys to itself may be gone.
  window.addEventListener('focus', () => look(true));
  // Back on this page, the web view shows it as it was left; the app took it to be gone.
  window.addEventListener('pageshow', ({ persisted }) => { if (persisted) look(true); });

  function bind() {
    const body = document.getElementById('settings-body');
    if (!available() || !body) return;
    const page = el('section', 'settings-page');
    page.dataset.page = 'shortcut';
    page.id = 'shortcut-section';
    page.hidden = true;
    body.append(page);
    cedarSettingsShell.register({
      id: 'shortcut', label: tr('summon.title'), title: tr('summon.title'), description: tr('summon.what'),
      render, summary: () => (state.on ? names(state.keys) || null : tr('settings.off')), footer: false,
    });
  }

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', bind);
  else bind();
})();
