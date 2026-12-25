'use strict';

// The lock: Cedar's databases encrypted behind a password (chat/src/vault.rs, cedar's /v1/vault).
// Two things, shared by every page:
//
//   * The lock screen. A locked server serves the pages but no data: /api/config says
//     "locked": true and every other /api call answers 423. This file then covers the page with
//     a dialog that takes the password (or the recovery key), sends it to POST /api/unlock,
//     waits for the server to come back unlocked, and reloads. It needs no access token.
//   * The "Encryption" page of Settings (framed by settings-shell.js, id `security`):
//     turn encryption on with a password (the recovery key is shown once), lock now, change the
//     password, remove a device that was enrolled to unlock by itself (POST /api/vault/devices), turn it off again.
//     Turning it on or off restarts the servers, so the page waits for them (`changing`).
//
// The page that has Settings hands over its helpers through cedarLock.init({ toast }); the
// lock screen needs nothing and starts by itself.

const cedarLock = (() => {
  const TOKEN_KEY = 'cedar-chat-token';
  const ADMIN_KEY = 'cedar-chat-admin';
  const MIN_PASSWORD = 8;

  let deps = { toast: () => {} };
  let screen = null;       // the lock screen's dialog, while it shows
  let checking = false;    // a 423 is being looked into
  let settling = false;    // a change this page started is on its way through the servers
  let status = null;       // GET /api/vault, as last loaded
  let recoveryKey = '';    // shown until the person says they have it
  let pageSection = null;
  const listeners = new Set();  // told when what is known of encryption changes (encryption())

  /** What GET /api/vault last said, kept and passed on to whoever shows it elsewhere. */
  function setStatus(v) {
    const before = encryption();
    status = v;
    if (encryption() !== before) for (const fn of listeners) fn(encryption());
  }

  /** 'on' or 'off' for this Cedar's database, or null while unknown or not available. */
  function encryption() {
    if (!status?.available) return null;
    return status.enabled ? 'on' : 'off';
  }
  let adminEnabled = false;  // this Cedar has an admin password (/api/config)

  const nativeFetch = window.fetch.bind(window);
  const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

  function el(tag, className, text) {
    const e = document.createElement(tag);
    if (className) e.className = className;
    if (text !== undefined) e.textContent = text;
    return e;
  }

  function button(label, onClick, className = 'copy-btn') {
    const b = el('button', className, label);
    b.type = 'button';
    b.addEventListener('click', onClick);
    return b;
  }

  function field(label, attrs = {}) {
    const wrap = el('label', 'cedar-lock-field');
    const input = el('input');
    input.type = 'password';
    Object.assign(input, attrs);
    wrap.append(el('span', '', label), input);
    return { wrap, input };
  }

  // How hard a new password would be to guess, judged here as it is typed; it is never sent
  // anywhere for this. A rough estimate, not zxcvbn: the size of the alphabet it draws from,
  // times its length once repeats, runs (abc, 4321, qwerty) and well-known passwords are
  // discounted. 0: too short, 1: weak, 2: fair, 3: good, 4: strong.
  const COMMON = new Set(('password passwort motdepasse contrasena contraseña qwerty qwertz azerty '
    + 'letmein welcome admin administrator iloveyou monkey dragon sunshine princess football '
    + 'baseball master shadow superman batman trustno1 secret hello freedom whatever cedar '
    + 'abc123 changeme default login starwars pokemon').split(' '));
  const ROWS = ['abcdefghijklmnopqrstuvwxyz', '01234567890', 'qwertyuiop', 'asdfghjkl', 'zxcvbnm', 'qwertzuiop', 'azertyuiop'];

  function strength(password) {
    const chars = [...password];
    if (chars.length < MIN_PASSWORD) return { level: 0, common: false };
    const base = password.toLowerCase().replace(/[^\p{L}]+$/u, '').replace(/^[^\p{L}]+/u, '');
    const common = COMMON.has(base) || COMMON.has(password.toLowerCase())
      || /^(\d)\1*$/.test(password) || /^(.+?)\1+$/.test(password) && new Set(chars).size <= 3;
    let pool = 0;
    if (/[a-z]/.test(password)) pool += 26;
    if (/[A-Z]/.test(password)) pool += 26;
    if (/\d/.test(password)) pool += 10;
    if (/[\x20-\x2f\x3a-\x40\x5b-\x60\x7b-\x7e]/.test(password)) pool += 33;
    if (/[^\x00-\x7e]/.test(password)) pool += 100;
    // Characters that repeat the one before, or carry on a run, add little.
    const lower = chars.map((c) => c.toLowerCase());
    let effective = 0;
    for (let i = 0; i < lower.length; i += 1) {
      const pair = (lower[i - 1] || '') + lower[i];
      const run = i > 0 && ROWS.some((r) => r.includes(pair) || [...r].reverse().join('').includes(pair));
      effective += i > 0 && (lower[i] === lower[i - 1] || run) ? 0.25 : 1;
    }
    const bits = effective * Math.log2(Math.max(pool, 2));
    if (common) return { level: 1, common: true };
    const level = bits < 40 ? 1 : bits < 60 ? 2 : bits < 80 ? 3 : 4;
    return { level, common: false };
  }

  /** The meter under a new-password box: four bars and a word, read out as it changes. */
  function strengthMeter(input) {
    const meter = el('div', 'cedar-lock-strength');
    meter.dataset.level = '0';
    const bars = el('div', 'cedar-lock-strength-bars');
    bars.setAttribute('aria-hidden', 'true');
    for (let i = 0; i < 4; i += 1) bars.append(el('span'));
    const text = el('span', 'cedar-lock-strength-text');
    text.setAttribute('aria-live', 'polite');
    meter.append(bars, text);
    const update = () => {
      const value = input.value;
      meter.hidden = !value;
      if (!value) return;
      const { level, common } = strength(value);
      meter.dataset.level = String(level);
      const word = tr(`lock.strength.${level}`);
      const hint = level === 0 ? tr('lock.tooShort', { count: MIN_PASSWORD })
        : common ? tr('lock.strength.common')
        : level <= 2 ? tr('lock.strength.hint') : '';
      text.textContent = hint ? `${word}. ${hint}` : word;
    };
    input.addEventListener('input', update);
    update();
    return { meter, update };
  }

  function stored(store, key) {
    try { return store.getItem(key) || ''; } catch { return ''; }
  }

  async function call(method, path, body) {
    const headers = {};
    const token = stored(localStorage, TOKEN_KEY);
    if (token) headers.Authorization = `Bearer ${token}`;
    const admin = stored(sessionStorage, ADMIN_KEY);
    if (admin) headers['X-Admin-Token'] = admin;
    if (body !== undefined) headers['Content-Type'] = 'application/json';
    const res = await nativeFetch(`/api${path}`, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
    const data = res.status === 204 ? null : await res.json().catch(() => null);
    if (!res.ok) {
      const err = new Error(data?.error?.message || tr('lock.failed', { status: String(res.status) }));
      err.status = res.status;
      err.code = data?.error?.code || '';
      throw err;
    }
    return data;
  }

  /** What went wrong, in the person's language where we know what it was. */
  function explain(e) {
    if (e.code === 'wrong_credential') return tr('lock.wrong');
    if (e.status === 429) return tr('lock.tooMany');
    return e.message;
  }

  async function serverLocked() {
    try {
      const res = await nativeFetch('/api/config', { cache: 'no-store' });
      return res.ok && (await res.json()).locked === true;
    } catch {
      return null;  // away: restarting
    }
  }

  // -- the lock screen ---------------------------------------------------------------------------

  function showScreen() {
    if (screen) return;
    const dialog = el('dialog', 'cedar-lock');
    screen = dialog;
    // Nothing behind it works, so it does not close.
    dialog.addEventListener('cancel', (e) => e.preventDefault());

    const mark = el('img', 'cedar-lock-mark');
    mark.src = '/assets/cedar-mark.svg';
    mark.alt = '';
    const title = el('h3', '', tr('lock.title'));
    const lead = el('p', '', tr('lock.lead'));
    let byKey = false;
    const { wrap, input } = field(tr('lock.password'), { autocomplete: 'current-password', required: true });
    const error = el('p', 'cedar-lock-error');
    error.hidden = true;
    const submit = el('button', 'primary', tr('lock.unlock'));
    submit.type = 'submit';
    const other = button(tr('lock.useKey'), () => {
      byKey = !byKey;
      wrap.firstChild.textContent = tr(byKey ? 'lock.recoveryKey' : 'lock.password');
      input.type = byKey ? 'text' : 'password';
      input.autocomplete = byKey ? 'off' : 'current-password';
      input.spellcheck = false;
      input.value = '';
      other.textContent = tr(byKey ? 'lock.usePassword' : 'lock.useKey');
      input.focus();
    }, 'cedar-lock-link');
    const form = el('form', 'cedar-lock-form');
    const acts = el('div', 'cedar-lock-acts');
    acts.append(other, submit);
    form.append(wrap, error, acts);
    form.addEventListener('submit', async (e) => {
      e.preventDefault();
      if (!input.value) return;
      error.hidden = true;
      submit.disabled = true;
      input.disabled = true;
      submit.textContent = tr('lock.unlocking');
      try {
        await call('POST', '/unlock', byKey ? { recovery_key: input.value } : { password: input.value });
        input.value = '';
        await opened();
      } catch (err) {
        error.textContent = explain(err);
        error.hidden = false;
        submit.disabled = false;
        input.disabled = false;
        submit.textContent = tr('lock.unlock');
        input.select();
      }
    });
    dialog.append(mark, title, lead, form);
    document.body.append(dialog);
    dialog.showModal();
    input.focus();
    // Unlocked from somewhere else (a phone, another tab): this page opens too.
    (async () => {
      while (screen === dialog) {
        await sleep(3000);
        if (screen === dialog && (await serverLocked()) === false && !submit.disabled) await opened();
      }
    })();
  }

  /** The server took the unlock: wait until it is back as itself, then load the page afresh. */
  async function opened() {
    for (let i = 0; i < 600; i++) {
      if ((await serverLocked()) === false) break;
      await sleep(300);
    }
    window.location.reload();
  }

  /** A request was refused as locked. Cedar may be locked while this server has yet to follow,
   *  or a change is passing through; only a server that says it is locked gets the screen. */
  async function sawLocked() {
    if (screen || checking || settling) return;
    checking = true;
    try {
      for (let i = 0; i < 20 && !screen; i++) {
        const locked = await serverLocked();
        if (locked === true) showScreen();
        else if (locked === false && i > 12) break;
        await sleep(500);
      }
    } finally {
      checking = false;
    }
  }

  // Every module has its own fetch helper, so the one place that sees them all is fetch itself.
  window.fetch = async (...args) => {
    const res = await nativeFetch(...args);
    if (res.status === 423) sawLocked();
    return res;
  };

  // -- the Settings page -------------------------------------------------------------------------

  function shell() {
    return typeof cedarSettingsShell === 'undefined' ? null : cedarSettingsShell;
  }

  function note(text, className = 'cedar-set-note') {
    return el('p', className, text);
  }

  function block(title, ...children) {
    const b = el('div', 'cedar-set-block');
    b.append(el('div', 'settings-eyebrow', title), ...children);
    return b;
  }

  function row(title, description) {
    const r = el('div', 'cedar-set-integration');
    const main = el('div', 'cedar-set-integration-main');
    main.append(el('strong', '', title));
    if (description) main.append(el('small', '', description));
    const side = el('div', 'cedar-set-integration-side');
    r.append(main, side);
    return { row: r, main, side };
  }

  /** A small form: fields, one button, and a line for what went wrong. `run` gets the values. */
  function form(fields, label, run, className = 'primary') {
    const f = el('form', 'cedar-lock-set-form');
    const inputs = fields.map((spec) => field(spec.label, spec.attrs));
    const meters = fields.flatMap((spec, i) => {
      if (!spec.strength) return [];
      const m = strengthMeter(inputs[i].input);
      inputs[i].wrap.append(m.meter);
      return [m];
    });
    const error = note('', 'cedar-set-error');
    error.hidden = true;
    const submit = el('button', className, label);
    submit.type = 'submit';
    f.append(...inputs.map((i) => i.wrap), error, submit);
    f.addEventListener('submit', async (e) => {
      e.preventDefault();
      error.hidden = true;
      submit.disabled = true;
      try {
        await run(inputs.map((i) => i.input.value));
        for (const i of inputs) i.input.value = '';
        for (const m of meters) m.update();
      } catch (err) {
        error.textContent = err.status ? explain(err) : err.message;
        error.hidden = false;
      } finally {
        submit.disabled = false;
      }
    });
    return f;
  }

  /** What someone who may not change anything sees: on a Cedar with an admin password, the box
   *  for it, so that whoever knows it can go on from here; otherwise who can. */
  function adminGate(section) {
    if (!adminEnabled) return note(tr('lock.notYours'));
    const gate = form(
      [{ label: tr('lock.adminPassword'), attrs: { autocomplete: 'off', required: true } }],
      tr('lock.adminContinue'),
      async ([token]) => {
        try { sessionStorage.setItem(ADMIN_KEY, token.trim()); } catch { throw new Error(tr('lock.adminNoStorage')); }
        const s = await call('GET', '/vault');
        if (!s.manage) {
          try { sessionStorage.removeItem(ADMIN_KEY); } catch { /* nothing was kept then */ }
          throw new Error(tr('lock.adminWrong'));
        }
        setStatus(s);
        render(section);
      },
    );
    const wrap = el('div', 'cedar-lock-gate');
    wrap.append(note(tr('lock.needsAdmin')), gate);
    return wrap;
  }

  function newPassword(password, again) {
    if (password.length < MIN_PASSWORD) throw new Error(tr('lock.tooShort', { count: MIN_PASSWORD }));
    if (password !== again) throw new Error(tr('lock.mismatch'));
  }

  /** Wait while a change restarts the servers, then draw the page again. */
  async function settle(done) {
    renderBusy();
    await waitFor(done);
    if (pageSection) await renderPage(pageSection);
  }

  /** Waits, without the lock screen, until the servers are through a change: `done(status)`. */
  async function waitFor(done) {
    settling = true;
    try {
      for (let i = 0; i < 400; i++) {
        await sleep(700);
        try {
          const s = await call('GET', '/vault');
          if (!s.changing && done(s)) { setStatus(s); return true; }
        } catch { /* restarting */ }
      }
      return false;
    } finally {
      settling = false;
    }
  }

  /** Turns encryption on with `password` (checked by checkNewPassword first). Answers the
   *  recovery key at once, and `settled`, which resolves once Cedar is back, encrypted and open. */
  async function turnOn(password) {
    const answer = await call('POST', '/vault', { password });
    return { recoveryKey: answer.recovery_key || '', settled: waitFor((v) => v.enabled && !v.locked) };
  }

  /** GET /api/vault, fresh. */
  async function vault() {
    const v = await call('GET', '/vault');
    setStatus(v);
    return v;
  }

  function recoveryBlock() {
    const key = el('code', 'cedar-lock-key', recoveryKey);
    const acts = el('div', 'cedar-lock-acts');
    acts.append(
      button(tr('lock.copy'), async () => {
        try { await navigator.clipboard.writeText(recoveryKey); deps.toast(tr('lock.copied')); } catch { deps.toast(tr('lock.copyFailed')); }
      }),
      button(tr('lock.savedIt'), () => { recoveryKey = ''; if (pageSection) render(pageSection); }, 'primary'),
    );
    return block(tr('lock.recoveryTitle'), note(tr('lock.recoveryNote')), key, acts);
  }

  function renderBusy() {
    if (!pageSection) return;
    const parts = [];
    if (recoveryKey) parts.push(recoveryBlock());
    parts.push(note(tr('lock.changing')));
    pageSection.replaceChildren(...parts);
  }

  function render(section) {
    const s = status;
    const parts = [];
    if (recoveryKey) parts.push(recoveryBlock());
    if (!s.available) {
      parts.push(note(tr('lock.unavailable')));
    } else if (!s.enabled) {
      const intro = [note(tr('lock.offNote')), note(tr('lock.lockedMeans')), note(tr('lock.notCovered'))];
      if (s.manage) {
        intro.push(form(
          [
            { label: tr('lock.newPassword'), strength: true, attrs: { autocomplete: 'new-password', required: true, minLength: MIN_PASSWORD } },
            { label: tr('lock.again'), attrs: { autocomplete: 'new-password', required: true } },
          ],
          tr('lock.turnOn'),
          async ([password, again]) => {
            newPassword(password, again);
            const answer = await call('POST', '/vault', { password });
            recoveryKey = answer.recovery_key || '';
            settle((v) => v.enabled && !v.locked);
          },
        ));
      } else {
        intro.push(adminGate(section));
      }
      parts.push(block(tr('lock.encryption'), ...intro));
    } else {
      const state = row(tr('lock.encryption'), tr('lock.onNote'));
      state.side.append(el('span', 'cedar-set-badge ok', tr('lock.on')));
      if (s.manage) {
        state.side.append(button(tr('lock.lockNow'), async () => {
          if (!(await cedarConfirm(tr('lock.lockConfirm'), { ok: tr('lock.lockNow') }))) return;
          try {
            await call('POST', '/lock');
            showScreen();
          } catch (e) { deps.toast(explain(e)); }
        }, 'primary'));
      }
      parts.push(block(tr('lock.encryption'), state.row, note(tr('lock.lockedMeans')), note(tr('lock.notCovered'))));

      const devices = (s.devices || []).map((d) => {
        const r = row(d.name, tr('lock.deviceSince', { date: new Date(d.created_at * 1000).toLocaleDateString(cedarI18n.locale) }));
        if (s.manage) {
          r.side.append(button(tr('lock.remove'), async () => {
            if (!(await cedarConfirm(tr('lock.removeConfirm', { name: d.name }), { ok: tr('lock.remove') }))) return;
            try { await call('DELETE', `/vault/devices/${encodeURIComponent(d.id)}`); } catch (e) { deps.toast(explain(e)); }
            renderPage(section);
          }));
        }
        return r.row;
      });
      if (devices.length) parts.push(block(tr('lock.devices'), note(tr('lock.devicesNote')), ...devices));

      if (s.manage) {
        parts.push(block(tr('lock.changePassword'), note(tr('lock.changeNote')), form(
          [
            { label: tr('lock.currentOrKey'), attrs: { autocomplete: 'current-password', required: true } },
            { label: tr('lock.newPassword'), strength: true, attrs: { autocomplete: 'new-password', required: true, minLength: MIN_PASSWORD } },
            { label: tr('lock.again'), attrs: { autocomplete: 'new-password', required: true } },
          ],
          tr('lock.change'),
          async ([current, password, again]) => {
            newPassword(password, again);
            // The first box takes either; a recovery key is tried when the password is refused.
            try {
              await call('PUT', '/vault/password', { password: current, new_password: password });
            } catch (e) {
              if (e.code !== 'wrong_credential' && e.status !== 429) throw e;
              await call('PUT', '/vault/password', { recovery_key: current, new_password: password });
            }
            deps.toast(tr('lock.changed'));
          },
        )));
        parts.push(block(tr('lock.rotateTitle'), note(tr('lock.rotateNote')), form(
          [
            { label: tr('lock.currentOrKey'), attrs: { autocomplete: 'current-password', required: true } },
            { label: tr('lock.newPassword'), strength: true, attrs: { autocomplete: 'new-password', required: true, minLength: MIN_PASSWORD } },
            { label: tr('lock.again'), attrs: { autocomplete: 'new-password', required: true } },
          ],
          tr('lock.rotate'),
          async ([current, password, again]) => {
            newPassword(password, again);
            let answer;
            try {
              answer = await call('POST', '/vault/rotate', { password: current, new_password: password });
            } catch (e) {
              if (e.code !== 'wrong_credential' && e.status !== 429) throw e;
              answer = await call('POST', '/vault/rotate', { recovery_key: current, new_password: password });
            }
            recoveryKey = answer.recovery_key || '';
            settle((v) => v.enabled && !v.locked);
          },
        )));
        parts.push(block(tr('lock.turnOffTitle'), note(tr('lock.turnOffNote')), form(
          [{ label: tr('lock.password'), attrs: { autocomplete: 'current-password', required: true } }],
          tr('lock.turnOff'),
          async ([password]) => {
            await call('DELETE', '/vault', { password });
            settle((v) => !v.enabled);
          },
          'copy-btn cedar-lock-danger',
        )));
      } else {
        parts.push(block(tr('lock.manage'), adminGate(section)));
      }
    }
    section.replaceChildren(...parts);
  }

  async function renderPage(section) {
    pageSection = section;
    if (settling) { renderBusy(); return; }
    section.replaceChildren(note(tr('lock.loading')));
    try {
      setStatus(await call('GET', '/vault'));
      if (!status.manage) adminEnabled = (await (await nativeFetch('/api/config')).json()).admin_enabled === true;
    } catch (e) {
      status = null;
      section.replaceChildren(note(tr('lock.loadFailed', { error: e.message }), 'cedar-set-error'));
      return;
    }
    if (status.changing) { settle(() => true); return; }
    render(section);
    shell()?.refresh('security');
  }

  function summary() {
    if (!status) return null;
    if (!status.available) return tr('lock.summary.unavailable');
    return status.enabled ? tr('lock.on') : { text: tr('lock.off'), kind: '' };
  }

  function bind() {
    const s = shell();
    if (!s) return;
    const body = document.getElementById('settings-body');
    if (body && !body.querySelector('.settings-page[data-page="security"]')) {
      const page = el('section', 'settings-page');
      page.dataset.page = 'security';
      page.hidden = true;
      body.append(page);
    }
    s.register({
      id: 'security', label: tr('lock.label'), title: tr('lock.label'),
      description: tr('lock.description'),
      render: renderPage, summary, footer: false,
    });
    // The nav shows On or Off before the page was ever opened.
    call('GET', '/vault').then((v) => { setStatus(v); s.refresh('security'); }).catch(() => {});
  }

  function init(helpers) {
    deps = { ...deps, ...helpers };
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', bind);
    else bind();
  }

  // A page opened on a locked server: the lock screen first.
  serverLocked().then((locked) => { if (locked) showScreen(); });

  /** Opens Settings on this page, for a link elsewhere ("Stored unencrypted · Turn on encryption"). */
  function openSettings() {
    const s = shell();
    if (s) s.open('security');
  }

  return {
    init, encryption, openSettings,
    // For the first-run setup (setup.js), which offers encryption as one of its steps.
    vault, turnOn, checkNewPassword: newPassword, meter: strengthMeter, minPassword: MIN_PASSWORD,
    onChange: (fn) => { listeners.add(fn); return () => listeners.delete(fn); },
  };
})();
