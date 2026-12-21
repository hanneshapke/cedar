'use strict';

// "Show me how" and "Do it for me", shared by every UI. With the first, Cedar shows the person
// each step on their own screen and they do it themselves (cedar's guide runs; see "Showing the
// user how" in the README). With the second, Cedar does each step itself while they watch
// (cedar's operator runs): every action is marked on the screen before it is made, moving the
// pointer pauses it, and the panel's Stop ends it. Only in
// the Cedar app on the computer cedar runs on (`window.__CEDAR_DESKTOP_GUIDE__`), with a cedar
// that can look at that screen (`defaults.guide` of GET /api/settings).
//
// Four pieces:
//
//   - The two switches in the composer, of which one can be on: the next message starts a
//     guide run or an operator run. With more
//     than one display connected, a list beside it says which one Cedar looks at and shows the
//     steps on; the choice is remembered.
//   - Its one approval: when the person allows Cedar to look, the app is told first, so Cedar's
//     window is out of the way before the screen is looked at.
//   - Each step (`guide.step`): a note in the conversation with Done and I'm stuck, and, in the
//     app, a mark on the screen and a small panel with the same buttons.
//   - Once the reply is written: the steps the person did can be saved as an action.
//
// The app is told by sending the window to /__cedar-app/guide/…, which it catches, and answers
// with `cedar-guide` events: `{displays: [{id, name, main}]}` when asked which displays there
// are (guide/displays), `{answer: "done" | "stuck" | "stop", id}` from the panel's
// buttons, `{failed}` when it could not put anything on the screen (the steps are still in the
// conversation).
//
// Each app hands over its helpers through cedarGuide.init(), calls cedarGuide.start() once the
// access token is known, asks cedarGuide.wanted() when it sends a message, and passes on what a
// guide turn does (allowing(), step(), answered(), finished()):
//
//   api(method, path, body) -> Promise<json>   the app's /api client (sends the access token)
//   toast(message)                             a short notice
//   form                                       the composer <form>
//   before                                     the element the switch goes before (the send button)
//   stop()                                     stop the response being written

const cedarGuide = (() => {
  /** How long the app gets to step aside before cedar looks at the screen. */
  const STEP_ASIDE_MS = 600;
  /** Requests to the app are navigations, and one made right after another replaces it. */
  const APP_GAP_MS = 120;

  let deps = null;
  /** Where the chosen display is remembered: `{id, name}`. */
  const DISPLAY_KEY = 'cedar.guide.display';

  let button = null;
  let picker = null;     // which display, shown while there is more than one
  let displays = [];     // the displays the app listed: [{id, name, main}], the main one first
  let supported = false; // this cedar can look at this computer's screen
  let wanted = false;    // the next message is followed on the screen
  let mode = 'guide';    // how: 'guide' (the person does each step) or 'operate' (Cedar does)
  let doIt = null;       // the "Do it for me" switch
  let appUp = false;     // the app has its panel on the screen
  const turns = new Map(); // turn id -> { steps: [{id, number, text, answer, el}], live }
  let queue = Promise.resolve();

  const inApp = () => window.__CEDAR_DESKTOP_GUIDE__ === true;
  const offered = () => inApp() && supported;

  function el(tag, className, text) {
    const e = document.createElement(tag);
    if (className) e.className = className;
    if (text !== undefined) e.textContent = text;
    return e;
  }

  /** Tell the app, one request after the other. */
  function tell(path, name, value, more = '') {
    if (!inApp()) return queue;
    queue = queue.then(() => new Promise((resolve) => {
      window.location.href = `/__cedar-app/guide/${path}${name ? `?${name}=${encodeURIComponent(JSON.stringify(value))}${more}` : ''}`;
      setTimeout(resolve, APP_GAP_MS);
    }));
    return queue;
  }

  /** The panel's words: the app has no translations of its own. */
  const labels = (operates) => ({
    mode: operates ? 'operate' : 'guide',
    title: tr(operates ? 'operate.panel.title' : 'guide.panel.title'),
    looking: tr('guide.panel.looking'),
    step: tr('guide.stepNumber', { n: '{n}' }),
    done: tr('guide.done'),
    stuck: tr('guide.stuck'),
    stop: tr('guide.stop'),
    resume: tr('operate.resume'),
  });

  /** The display chosen earlier, if it is still connected: by its number, else by its name. */
  function remembered() {
    let kept = null;
    try { kept = JSON.parse(localStorage.getItem(DISPLAY_KEY) || 'null'); } catch { /* nothing kept */ }
    if (!kept) return null;
    return displays.find((d) => d.id === kept.id) || displays.find((d) => d.name && d.name === kept.name) || null;
  }

  /** The display to look at and show the steps on, when it is not the main one. */
  function display() {
    if (displays.length < 2) return null;
    const chosen = remembered();
    return chosen && !chosen.main ? chosen.id : null;
  }

  function render() {
    if (!button) return;
    const on = wanted && offered();
    button.hidden = doIt.hidden = !offered();
    button.setAttribute('aria-pressed', String(on && mode === 'guide'));
    doIt.setAttribute('aria-pressed', String(on && mode === 'operate'));
    // Which display: only a question with more than one.
    picker.hidden = !on || displays.length < 2;
    if (picker.hidden) return;
    const chosen = remembered() || displays.find((d) => d.main) || displays[0];
    picker.replaceChildren(...displays.map((d) => {
      const option = el('option', '', d.main ? tr('guide.displayMain', { name: d.name }) : d.name);
      option.value = String(d.id);
      option.selected = d === chosen;
      return option;
    }));
  }

  function turnOf(turn) {
    let entry = turns.get(turn.id);
    if (!entry) {
      // A turn that was over when the page loaded is only read back: nothing of it is shown on the screen.
      entry = { steps: [], live: turn.status === 'queued' || turn.status === 'running' };
      turns.set(turn.id, entry);
    }
    return entry;
  }

  function settle(step, answer, note) {
    if (step.answer) return;
    step.answer = answer;
    step.el.dataset.state = answer;
    step.el.querySelector('.cedar-guide-buttons')?.remove();
    const key = step.kind === 'paused'
      ? { done: 'operate.answered.resumed', timeout: 'guide.answered.timeout' }[answer]
      : { done: 'guide.answered.done', stuck: 'guide.answered.stuck', timeout: 'guide.answered.timeout' }[answer];
    if (key) step.el.append(el('div', 'cedar-guide-answer', note ? `${tr(key)} ${note}` : tr(key)));
  }

  async function answer(turnId, step, value) {
    if (step.answer || step.sending) return;
    step.sending = true;
    for (const b of step.el.querySelectorAll('button')) b.disabled = true;
    try {
      await deps.api('POST', `/turns/${turnId}/guide/${encodeURIComponent(step.id)}`, { answer: value });
    } catch (e) {
      deps.toast(e.message);
      for (const b of step.el.querySelectorAll('button')) b.disabled = false;
    } finally {
      step.sending = false;
    }
  }

  /** The app's panel was used, or the app could not show it. */
  function fromApp(event) {
    const d = event.detail || {};
    if (Array.isArray(d.displays)) {
      displays = d.displays.filter((x) => x && Number.isInteger(x.id)).map((x) => ({ id: x.id, name: String(x.name || x.id), main: Boolean(x.main) }));
      render();
      return;
    }
    if (d.failed) {
      appUp = false;
      deps?.toast(tr('guide.appFailed'));
      return;
    }
    if (d.answer === 'stop') { appUp = false; deps?.stop(); return; }
    if (d.answer !== 'done' && d.answer !== 'stuck') return;
    for (const [turnId, entry] of turns) {
      const step = entry.steps.find((s) => !s.answer && (d.id == null || String(s.id) === String(d.id)));
      if (step && entry.live) { answer(turnId, step, d.answer); return; }
    }
  }

  // -- what a guide turn does ----------------------------------------------------------------------

  /** Whether an approval card is the one question of a guide turn: may Cedar look at the screen. */
  const asks = (started, approval) => Boolean(started?.guide || started?.operate) && approval?.rule === 'computer';

  /** How that card says it, in the reader's language: `{what, reason}`. */
  const asking = (started) => (started?.operate
    ? { what: 'operate.what', reason: tr('operate.reason') }
    : { what: 'guide.what', reason: tr('guide.reason') });

  /**
   * The person allowed Cedar to look: the app steps aside and shows its panel, before cedar is
   * told. `started` is the turn's `run.started`, which says which display the run looks at.
   */
  async function allowing(started) {
    if (!inApp()) return;
    appUp = true;
    const on = Number.isInteger(started?.guide_display) ? `&display=${started.guide_display}` : '';
    await tell('start', 'labels', labels(Boolean(started?.operate)), on);
    await new Promise((resolve) => setTimeout(resolve, STEP_ASIDE_MS));
  }

  /** A step of `turn` (the data of `guide.step`): the note for the conversation. */
  function step(turn, d) {
    const entry = turnOf(turn);
    // An operator run's steps: `acting` is an action Cedar is about to make, which nobody
    // answers; `paused` waits for the person to say go on.
    const kind = d.kind === 'acting' || d.kind === 'paused' ? d.kind : 'show';
    made(entry);
    const text = kind === 'paused' ? tr('operate.paused') : String(d.text || '');
    const s = { id: d.id, number: d.number, kind, text, answer: null, el: el('div', 'note cedar-guide-step') };
    s.el.dataset.state = kind === 'acting' ? 'acting' : 'pending';
    s.el.append(el('div', 'who', tr('guide.stepNumber', { n: String(d.number ?? entry.steps.length + 1) })), el('div', 'cedar-guide-text', s.text));
    if (entry.live) {
      const buttons = el('div', 'cedar-guide-buttons');
      const done = el('button', 'primary', tr(kind === 'paused' ? 'operate.resume' : 'guide.done'));
      const stuck = el('button', 'copy-btn', tr('guide.stuck'));
      done.type = stuck.type = 'button';
      done.addEventListener('click', () => answer(turn.id, s, 'done'));
      stuck.addEventListener('click', () => answer(turn.id, s, 'stuck'));
      buttons.append(...(kind === 'paused' ? [done] : [done, stuck]));
      if (kind !== 'acting') s.el.append(buttons);
      // Events read back arrive together, the answer right behind its step: only a step still
      // open a moment later is put on the screen.
      setTimeout(() => {
        if (s.answer || !entry.live) return;
        // After a reload the app still has its panel up, and doesn't need telling to show it.
        appUp = inApp();
        tell('show', 'step', { id: d.id, number: d.number, kind, text: s.text, target: d.target || null, screen: d.screen || null });
      }, 0);
    } else {
      s.el.dataset.state = 'read';
    }
    entry.steps.push(s);
    return s.el;
  }

  /** An action that was shown has been made by now: its mark is history. */
  function made(entry) {
    for (const s of entry.steps) {
      if (s.kind === 'acting' && !s.answer) { s.answer = 'made'; s.el.dataset.state = 'done'; }
    }
  }

  /** A `computer` call of `turn` returned: the action it showed is made, and its mark goes. */
  function acted(turn) {
    const entry = turns.get(turn.id);
    if (!entry || !entry.steps.some((s) => s.kind === 'acting' && !s.answer)) return;
    made(entry);
    if (entry.live && appUp) tell('wait');
  }

  /** A step was answered (the data of `guide.answered`), here or in the app's panel. */
  function answered(turn, d) {
    const entry = turnOf(turn);
    const s = entry.steps.find((x) => String(x.id) === String(d.id));
    if (!s) return;
    const open = !s.answer && entry.live;
    settle(s, d.answer, d.answer === 'stuck' ? d.note : '');
    if (open && appUp) tell('wait');
  }

  /**
   * The turn is over (`type` is its last event's). The app takes its panel down; a guide the
   * person followed to the end offers to be saved as an action, as the element returned.
   */
  function finished(turn, type) {
    const entry = turns.get(turn.id);
    if (!entry) return null;
    const live = entry.live;
    entry.live = false;
    made(entry);
    for (const s of entry.steps) {
      if (!s.answer) { s.el.querySelector('.cedar-guide-buttons')?.remove(); s.el.dataset.state = 'read'; }
    }
    if (live && inApp()) { appUp = false; tell('end'); }
    const did = entry.steps.filter((s) => s.kind === 'show' && s.answer === 'done').map((s) => s.text);
    if (type !== 'run.completed' || did.length < 2 || typeof cedarActions?.fromSteps !== 'function') return null;
    const offer = el('div', 'note cedar-guide-save');
    const save = el('button', 'copy-btn', tr('guide.save'));
    save.type = 'button';
    save.title = tr('guide.saveNote');
    save.addEventListener('click', () => {
      const goal = String(turn.prompt || '').replace(/\s+/g, ' ').trim();
      cedarActions.fromSteps({ title: goal.slice(0, 120), summary: '', steps: did, runs_on: 'own_computer' });
    });
    offer.append(save);
    return offer;
  }

  // -- the switch ----------------------------------------------------------------------------------

  function init(helpers) {
    deps = helpers;
    window.addEventListener('cedar-guide', fromApp);
    if (!deps.form || !deps.before) return;
    button = el('button', 'cedar-guide-offer');
    button.type = 'button';
    button.hidden = true;
    button.setAttribute('aria-pressed', 'false');
    const tip = el('span', 'cedar-guide-tip', tr('guide.offerText'));
    tip.id = 'cedar-guide-tip';
    tip.setAttribute('role', 'tooltip');
    button.setAttribute('aria-describedby', tip.id);
    const knob = el('span', 'cedar-guide-switch');
    knob.setAttribute('aria-hidden', 'true');
    button.append(knob, el('span', 'cedar-guide-label', tr('guide.button')), tip);
    const choose = (how) => () => {
      // One of the two, or neither: a press on the one that is on turns it off.
      wanted = !(wanted && mode === how);
      mode = how;
      render();
      // A display may have been connected or taken away since the page asked.
      if (wanted) tell('displays');
    };
    button.addEventListener('click', choose('guide'));
    doIt = el('button', 'cedar-guide-offer');
    doIt.type = 'button';
    doIt.hidden = true;
    doIt.setAttribute('aria-pressed', 'false');
    const doTip = el('span', 'cedar-guide-tip', tr('operate.offerText'));
    doTip.id = 'cedar-operate-tip';
    doTip.setAttribute('role', 'tooltip');
    doIt.setAttribute('aria-describedby', doTip.id);
    const doKnob = el('span', 'cedar-guide-switch');
    doKnob.setAttribute('aria-hidden', 'true');
    doIt.append(doKnob, el('span', 'cedar-guide-label', tr('operate.button')), doTip);
    doIt.addEventListener('click', choose('operate'));
    picker = el('select', 'cedar-guide-display');
    picker.hidden = true;
    picker.title = tr('guide.display');
    picker.setAttribute('aria-label', tr('guide.display'));
    picker.addEventListener('change', () => {
      const chosen = displays.find((d) => String(d.id) === picker.value);
      if (!chosen) return;
      try { localStorage.setItem(DISPLAY_KEY, JSON.stringify({ id: chosen.id, name: chosen.name })); } catch { /* not kept */ }
    });
    deps.before.before(button, doIt, picker);
  }

  /** Ask whether this cedar can show steps; the switch appears if so. */
  async function start() {
    if (!deps || !inApp()) return;
    try { supported = Boolean((await deps.api('GET', '/settings'))?.defaults?.guide); } catch { supported = false; }
    render();
    if (supported) tell('displays');
  }

  return { init, start, wanted: () => (wanted && offered() ? mode : null), display, asks, asking, acted, allowing, step, answered, finished };
})();
