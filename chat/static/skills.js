'use strict';

// Agent skills (cedar's SKILLS_DIR): the Skills page of Settings, which lists the server's skills
// and switches each on or off for this user, and the message box's slash commands, which invoke
// one by name.
//
// A skill that is on is offered to the agent by its description: the agent reads its
// instructions when a task calls for them. Typing `/` at the start of a word in the message box
// lists the skills that are on; picking one puts `/name ` in the box, and a message with such
// names in it, at the start or anywhere else, sends them along (`skills` of the message), so the
// run has their instructions from the start. The typed text is sent as it is, slash commands included. A skill that is off can still
// be invoked by name: switching it off only stops it being offered.
//
// In the desktop app, an admin picks the skills folder here: "Choose folder…" sends the window to
// /__cedar-app/skills/choose, the app shows the system's folder picker and saves the folder with
// cedar (the `skills_dir` admin setting), and answers through `cedarSkills.fromApp`. The app says
// it can (`window.__CEDAR_APP_SKILLS__`, with the folder it suggests for this computer) only
// while it runs the servers itself. "Use suggested folder" has the app make that folder and save it.

const cedarSkills = (() => {
  let api = null;
  let toast = () => {};
  let authHeaders = () => ({});
  /**
   * `GET /api/skills`: `{ enabled, turned_off, skills: [{ name, description, version, enabled,
   * files, ... }], left_out?, dir? }`; `dir` (the folder in use, or null) only for an admin.
   */
  let data = null;
  let loading = null;
  let failed = false;
  const open = new Set();      // names whose instructions are shown
  const texts = new Map();     // name -> instructions
  const boxes = new Set();     // the message boxes the menu is on, to colour again once skills load

  function el(tag, className, text) {
    const e = document.createElement(tag);
    if (className) e.className = className;
    if (text !== undefined) e.textContent = text;
    return e;
  }

  function load(force) {
    if (!api) return Promise.resolve(null);
    if (loading && !force) return loading;
    loading = api('GET', '/skills')
      .then((d) => { data = d; failed = false; boxes.forEach(paint); return d; })
      .catch(() => { failed = true; data = null; return null; })
      // The Today page has skills in its box but no Settings.
      .finally(() => { if (typeof cedarSettingsShell !== 'undefined') cedarSettingsShell.refresh('skills'); });
    return loading;
  }

  const installed = () => data?.skills || [];
  const find = (name) => installed().find((s) => s.name === name);

  // -- invoking ----------------------------------------------------------------------------------

  /**
   * The `/name` words of a message that name skills the server has, wherever they are, as
   * `{ start, end, name }`: a `/` at the start or after a space or line break, and a name that
   * ends the text or is followed by a space or `.,;:!?)`, so `a/b`, `/usr/bin` and `/csv-reports`
   * are not commands. At most `limits.named_per_run` (five) different skills, the first ones.
   * These are what the message invokes, and what the message box colours.
   */
  const COMMAND = /(^|\s)(\/([a-z0-9-]+))(?=$|[\s.,;:!?)])/g;

  function commands(text) {
    const out = [];
    const max = data?.limits?.named_per_run || 5;
    const names = new Set();
    for (const m of String(text).matchAll(COMMAND)) {
      const name = m[3];
      if (!find(name)) continue;
      if (!names.has(name) && names.size === max) continue;
      names.add(name);
      const start = m.index + m[1].length;
      out.push({ start, end: start + m[2].length, name });
    }
    return out;
  }

  /** The skills a message invokes (see `commands`), each once. */
  function invoked(text) {
    return [...new Set(commands(text).map((c) => c.name))];
  }

  /**
   * Why a message can't go as it is: it names skills and asks nothing else (`/brief-messages`
   * alone), so the run would have a way to answer and nothing to answer. The message to show
   * where it was typed; empty when the message is fine.
   */
  function needsTask(text) {
    const found = commands(text);
    if (!found.length) return '';
    let rest = String(text);
    for (const c of [...found].reverse()) rest = rest.slice(0, c.start) + rest.slice(c.end);
    if (/[\p{L}\p{N}]/u.test(rest)) return '';
    return tr('skills.needTask', { names: invoked(text).map((n) => `/${n}`).join(' ') });
  }

  // -- colouring the commands --------------------------------------------------------------------

  /**
   * A layer behind the message box that draws its text, with the skill commands in the accent
   * colour, and code and quotes tinted (prompt-format.js). A textarea can't colour part of its
   * text, so while the box has any of these its own text is made transparent (the caret and the selection stay) and this layer shows through,
   * laid out exactly as the box is.
   */
  const layers = new WeakMap();

  function layerFor(textarea) {
    let layer = layers.get(textarea);
    if (layer) return layer;
    layer = el('div', 'cedar-skill-layer');
    layer.setAttribute('aria-hidden', 'true');
    textarea.insertAdjacentElement('beforebegin', layer);
    layers.set(textarea, layer);
    textarea.addEventListener('scroll', () => { layer.scrollTop = textarea.scrollTop; });
    if (typeof ResizeObserver !== 'undefined') new ResizeObserver(() => paint(textarea)).observe(textarea);
    return layer;
  }

  /** Copies what decides where the box's text goes, so the layer's lines break where the box's do. */
  function place(textarea, layer) {
    const cs = getComputedStyle(textarea);
    for (const prop of ['fontFamily', 'fontSize', 'fontWeight', 'fontStyle', 'lineHeight', 'letterSpacing', 'wordSpacing',
      'textTransform', 'textIndent', 'tabSize', 'paddingTop', 'paddingBottom',
      'borderTopWidth', 'borderRightWidth', 'borderBottomWidth', 'borderLeftWidth', 'direction']) {
      layer.style[prop] = cs[prop];
    }
    // Room for the box's scrollbar, when it has one.
    const borders = parseFloat(cs.borderLeftWidth) + parseFloat(cs.borderRightWidth);
    const bar = textarea.offsetWidth - textarea.clientWidth - borders;
    layer.style.paddingRight = `${parseFloat(cs.paddingRight) + Math.max(0, bar)}px`;
    layer.style.top = `${textarea.offsetTop}px`;
    // Room to the left of the text for a quote's bar, outside a box that has none itself.
    const room = Math.max(0, 8 - parseFloat(cs.paddingLeft));
    layer.style.paddingLeft = `${parseFloat(cs.paddingLeft) + room}px`;
    layer.style.left = `${textarea.offsetLeft - room}px`;
    layer.style.width = `${textarea.offsetWidth + room}px`;
    layer.style.height = `${textarea.offsetHeight}px`;
  }

  /**
   * Colour the box's skill commands, code and quotes, or show it plain when it has none. Only a textarea: a
   * one-line field (the Today page's answers) scrolls sideways, which the layer can't follow, so
   * there the commands are recognised and sent but not coloured.
   */
  function paint(textarea) {
    if (!textarea || textarea.tagName !== 'TEXTAREA') return;
    const found = data ? commands(textarea.value) : [];
    const colored = found.length > 0 || cedarPrompt.has(textarea.value);
    const layer = colored ? layerFor(textarea) : layers.get(textarea);
    textarea.classList.toggle('cedar-skill-colored', colored);
    if (!layer) return;
    layer.hidden = !colored;
    if (!colored) { layer.textContent = ''; return; }
    place(textarea, layer);
    const value = textarea.value;
    // A command has no backtick or space in it, so it is never half in a stretch of code.
    layer.replaceChildren(...cedarPrompt.draw(value, (start, end) => {
      const nodes = [];
      let at = start;
      for (const c of found) {
        if (c.start < start || c.end > end) continue;
        nodes.push(value.slice(at, c.start), el('span', 'cedar-skill-command', value.slice(c.start, c.end)));
        at = c.end;
      }
      nodes.push(value.slice(at, end));
      return nodes;
    }));
    layer.scrollTop = textarea.scrollTop;
  }

  /**
   * Colour the box again whenever its text is set from code (cleared once sent, filled from a
   * draft or by voice), which fires no `input` event: otherwise the layer would go on showing the
   * old commands over an empty box. The textarea's own `value` setter does the setting.
   */
  function repaintOnSet(textarea) {
    const own = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value');
    if (!own?.set || !own.configurable) return;
    Object.defineProperty(textarea, 'value', {
      configurable: true,
      get() { return own.get.call(this); },
      set(v) { own.set.call(this, v); paint(this); },
    });
  }

  /** Colour a prompt's box that has no slash menu (the agent form's), as `attach` does. */
  function color(textarea) {
    boxes.add(textarea);
    repaintOnSet(textarea);
    textarea.addEventListener('input', () => paint(textarea));
    textarea.addEventListener('keydown', cedarPrompt.edit);
    paint(textarea);
  }

  /**
   * Take `sent` out of the message box, once it is sent. What was typed after it in the meantime,
   * with or without a space between, stays for the next message; a text that no longer starts
   * with `sent` stays whole.
   */
  function clearSent(textarea, sent) {
    const text = textarea.value.trimStart();
    const rest = text.slice(sent.length);
    if (!text.startsWith(sent)) return;
    textarea.setRangeText('', 0, textarea.value.length - rest.trimStart().length, 'preserve');
    paint(textarea);
  }

  // -- the slash menu ----------------------------------------------------------------------------

  /**
   * Put the slash menu on a message box: typing `/` (and more of a name) at the start of a word,
   * anywhere in the box, lists the skills that are on and match; arrow keys move, Enter or Tab
   * picks, Escape closes.
   */
  function attach(textarea) {
    if (!textarea || textarea.dataset.skillsMenu) return;
    textarea.dataset.skillsMenu = '1';
    if (textarea.tagName === 'TEXTAREA') {
      boxes.add(textarea);
      repaintOnSet(textarea);
    }
    const menu = el('div', 'cedar-skill-menu');
    menu.id = `cedar-skill-menu-${Math.random().toString(36).slice(2, 8)}`;
    menu.setAttribute('role', 'listbox');
    menu.setAttribute('aria-label', tr('skills.menu.label'));
    menu.hidden = true;
    textarea.insertAdjacentElement('beforebegin', menu);
    textarea.setAttribute('aria-controls', menu.id);
    let matches = [];
    let active = 0;

    /** The `/word` before the caret, when it starts a word (at the start of the box or after a space). */
    function typedWord() {
      const caret = textarea.selectionStart;
      if (caret !== textarea.selectionEnd) return null;
      const before = textarea.value.slice(0, caret);
      const m = /(^|\s)\/([a-z0-9-]*)$/.exec(before);
      if (!m) return null;
      const start = caret - m[2].length - 1;
      let end = caret;
      while (end < textarea.value.length && /[a-z0-9-]/.test(textarea.value[end])) end += 1;
      return { start, end, prefix: m[2] };
    }

    function close() {
      menu.hidden = true;
      matches = [];
      textarea.removeAttribute('aria-activedescendant');
    }

    function draw() {
      menu.textContent = '';
      matches.forEach((s, i) => {
        const item = el('div', 'cedar-skill-item');
        item.id = `${menu.id}-${i}`;
        item.setAttribute('role', 'option');
        item.setAttribute('aria-selected', String(i === active));
        item.append(el('span', 'cedar-skill-item-name', `/${s.name}`), el('span', 'cedar-skill-item-desc', s.description || ''));
        // mousedown, not click: the box keeps its focus and caret.
        item.addEventListener('mousedown', (e) => { e.preventDefault(); pick(i); });
        menu.append(item);
      });
      menu.hidden = !matches.length;
      if (!menu.hidden) {
        textarea.setAttribute('aria-activedescendant', `${menu.id}-${active}`);
        menu.children[active]?.scrollIntoView({ block: 'nearest' });
      }
    }

    async function update() {
      const word = typedWord();
      if (!word) { close(); return; }
      if (!data && !failed) await load();
      const again = typedWord();
      if (!again) { close(); return; }
      const before = matches.map((s) => s.name).join();
      matches = installed().filter((s) => s.enabled !== false && s.name.startsWith(again.prefix));
      if (matches.map((s) => s.name).join() !== before) active = 0;
      draw();
    }

    function pick(i) {
      const s = matches[i];
      // Where the word is now: a message sent meanwhile leaves the box without an `input` event.
      const word = typedWord();
      if (!s || !word) { close(); return; }
      const { start, end } = word;
      const rest = textarea.value.slice(end).replace(/^\s*/, '');
      textarea.value = `${textarea.value.slice(0, start)}/${s.name} ${rest}`;
      const caret = start + s.name.length + 2;
      textarea.setSelectionRange(caret, caret);
      close();
      textarea.dispatchEvent(new Event('input', { bubbles: true }));
    }

    textarea.addEventListener('input', () => { paint(textarea); update(); });
    textarea.addEventListener('click', update);
    textarea.addEventListener('blur', close);
    // In the capture phase, so the box's own Enter (send) and Tab (take the example) don't
    // happen while the menu is open.
    textarea.addEventListener('keydown', (e) => {
      if (menu.hidden || e.isComposing) return;
      const keys = { ArrowDown: 1, ArrowUp: -1 };
      if (e.key in keys) {
        active = (active + keys[e.key] + matches.length) % matches.length;
        draw();
      } else if ((e.key === 'Enter' && !e.shiftKey) || (e.key === 'Tab' && !e.shiftKey)) {
        pick(active);
      } else if (e.key === 'Escape') {
        close();
      } else {
        return;
      }
      e.preventDefault();
      e.stopImmediatePropagation();
    }, true);
  }

  // -- Settings ----------------------------------------------------------------------------------

  function switchFor(skill, onDone) {
    const sw = el('button', 'cedar-set-switch');
    sw.type = 'button';
    sw.setAttribute('role', 'switch');
    sw.setAttribute('aria-label', skill.name);
    sw.setAttribute('aria-checked', String(skill.enabled !== false));
    sw.addEventListener('click', async () => {
      const on = sw.getAttribute('aria-checked') !== 'true';
      sw.disabled = true;
      try {
        const now = await api('PUT', `/skills/${encodeURIComponent(skill.name)}`, { enabled: on });
        skill.enabled = now?.enabled ?? on;
        sw.setAttribute('aria-checked', String(skill.enabled));
        onDone();
      } catch (e) {
        toast(tr('skills.switchFailed', { error: e.message }));
      } finally {
        sw.disabled = false;
      }
    });
    return sw;
  }

  async function showInstructions(skill, box, button) {
    if (open.has(skill.name)) {
      open.delete(skill.name);
      box.hidden = true;
      button.textContent = tr('skills.show');
      button.setAttribute('aria-expanded', 'false');
      return;
    }
    open.add(skill.name);
    button.setAttribute('aria-expanded', 'true');
    button.textContent = tr('skills.hide');
    box.hidden = false;
    if (!texts.has(skill.name)) {
      box.textContent = tr('skills.loading');
      try {
        const one = await api('GET', `/skills/${encodeURIComponent(skill.name)}`);
        texts.set(skill.name, one?.instructions || '');
      } catch (e) {
        open.delete(skill.name);
        box.textContent = tr('skills.loadOneFailed', { error: e.message });
        return;
      }
    }
    box.textContent = texts.get(skill.name);
  }

  function row(skill, onChange) {
    const wrap = el('div', 'cedar-skill');
    const r = el('div', 'cedar-set-row');
    const main = el('div', 'cedar-skill-main');
    const head = el('div', 'cedar-set-row-main');
    head.append(el('span', 'cedar-set-row-name', `/${skill.name}`));
    if (skill.version) head.append(el('span', 'cedar-set-row-sub', `v${skill.version}`));
    main.append(head, el('p', 'cedar-skill-desc', skill.description || ''));
    const side = el('span', 'cedar-set-row-side');
    const files = Array.isArray(skill.files) ? skill.files.length : 0;
    if (files) side.append(el('span', '', tr('skills.files', { count: files })));
    const more = el('button', 'linkish cedar-skill-more', tr('skills.show'));
    more.type = 'button';
    more.setAttribute('aria-expanded', 'false');
    side.append(more);
    if (canWrite()) {
      const edit = el('button', 'linkish cedar-skill-more', tr('skills.edit'));
      edit.type = 'button';
      edit.addEventListener('click', () => startEditing(skill));
      side.append(edit);
    }
    r.append(switchFor(skill, onChange), main, side);
    const box = el('pre', 'cedar-skill-text');
    box.hidden = true;
    more.addEventListener('click', () => showInstructions(skill, box, more));
    if (open.has(skill.name)) { open.delete(skill.name); showInstructions(skill, box, more); }
    wrap.append(r, box);
    return wrap;
  }

  // -- writing a skill, for an admin -------------------------------------------------------------
  //
  // New skill and Edit open a form on the page: a name (new skills only), the description the
  // agent decides by, and the instructions in Markdown. Saving writes the skill's SKILL.md in the
  // skills folder through cedar (POST /api/skills, PUT /api/skills/{name}/text), with the admin
  // token Settings -> Server unlocks (the app hands it over), since every user's runs may use it.

  const NAME = /^[a-z0-9]+(-[a-z0-9]+)*$/;
  /**
   * The form's state, kept as typed so a redraw keeps it:
   * `{ name, isNew, description, instructions, errors, error, saving }`. `errors` holds a message
   * per field (`name`, `description`, `instructions`), shown under that field; `error` is one that
   * belongs to no field (the server failed), shown above the buttons.
   */
  let editing = null;

  const adminToken = () => (typeof cedarSettings !== 'undefined' ? cedarSettings.adminToken() : '');

  /** Whether this user may write skills: an admin (cedar told the folder), with one chosen. */
  const canWrite = () => Boolean(data?.dir) && !data.turned_off && Boolean(adminToken());

  async function adminApi(method, path, body) {
    const headers = { ...authHeaders(), 'X-Admin-Token': adminToken(), 'Content-Type': 'application/json' };
    const res = await fetch(`/api${path}`, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
    const out = await res.json().catch(() => null);
    if (!res.ok) {
      const err = new Error(out?.error?.message || tr('settings.requestFailed', { status: res.status }));
      err.status = res.status;
      throw err;
    }
    return out;
  }

  function startNew() {
    editing = { name: '', isNew: true, description: '', instructions: '', errors: {}, error: '', saving: false };
    refreshPage();
    document.querySelector('.cedar-skill-form input')?.focus();
  }

  async function startEditing(skill) {
    editing = { name: skill.name, isNew: false, description: skill.description || '', instructions: texts.get(skill.name) ?? '', errors: {}, error: '', saving: false, loading: !texts.has(skill.name) };
    refreshPage();
    if (!editing.loading) return;
    const mine = editing;
    try {
      const one = await api('GET', `/skills/${encodeURIComponent(skill.name)}`);
      texts.set(skill.name, one?.instructions || '');
      if (editing === mine) { mine.instructions = texts.get(skill.name); mine.loading = false; }
    } catch (e) {
      if (editing === mine) { mine.error = tr('skills.loadOneFailed', { error: e.message }); mine.loading = false; }
    }
    refreshPage();
  }

  /**
   * One labelled input, with its hint and, right under the input, its error if it has one.
   * Typing in the field clears its error in place (no redraw, so the caret stays put).
   */
  function field(key, label, hint, input) {
    const wrap = el('label', 'cedar-skill-field');
    wrap.append(el('span', 'cedar-set-row-name', label), input);
    const message = editing.errors?.[key];
    if (message) {
      const err = el('span', 'cedar-skill-field-error', message);
      err.id = `cedar-skill-error-${key}`;
      err.setAttribute('role', 'alert');
      input.setAttribute('aria-invalid', 'true');
      input.setAttribute('aria-describedby', err.id);
      wrap.append(err);
      const mine = editing;
      input.addEventListener('input', () => {
        if (mine.errors) delete mine.errors[key];
        err.remove();
        input.removeAttribute('aria-invalid');
        input.removeAttribute('aria-describedby');
      }, { once: true });
    }
    if (hint) wrap.append(el('span', 'cedar-set-note', hint));
    return wrap;
  }

  function form() {
    const f = el('form', 'cedar-skill-form');
    f.noValidate = true;
    f.append(el('h3', '', editing.isNew ? tr('skills.form.newTitle') : tr('skills.form.editTitle', { name: editing.name })));
    if (editing.isNew) {
      const name = el('input');
      name.type = 'text';
      name.value = editing.name;
      name.placeholder = 'tidy-notes';
      name.maxLength = 64;
      name.autocapitalize = 'off';
      name.spellcheck = false;
      name.addEventListener('input', () => { editing.name = name.value; });
      f.append(field('name', tr('skills.form.name'), tr('skills.form.nameHint'), name));
    }
    const description = el('textarea');
    description.rows = 3;
    description.value = editing.description;
    description.maxLength = 1024;
    description.placeholder = tr('skills.form.descriptionPlaceholder');
    description.addEventListener('input', () => { editing.description = description.value; });
    f.append(field('description', tr('skills.form.description'), tr('skills.form.descriptionHint'), description));
    const instructions = el('textarea', 'cedar-skill-form-body');
    instructions.rows = 14;
    instructions.value = editing.instructions;
    instructions.disabled = Boolean(editing.loading);
    instructions.placeholder = editing.loading ? tr('skills.loading') : tr('skills.form.instructionsPlaceholder');
    instructions.spellcheck = false;
    instructions.addEventListener('input', () => { editing.instructions = instructions.value; });
    f.append(field('instructions', tr('skills.form.instructions'), tr('skills.form.instructionsHint'), instructions));
    if (editing.error) {
      const err = el('p', 'cedar-set-error', editing.error);
      err.setAttribute('role', 'alert');
      f.append(err);
    }
    const actions = el('div', 'cedar-skill-form-actions');
    if (!editing.isNew) {
      const del = button(tr('skills.form.delete'), () => deleteSkill(editing.name), 'copy-btn cedar-skill-delete');
      del.disabled = editing.saving;
      actions.append(del);
    }
    actions.append(el('span', 'cedar-set-note', tr('skills.form.shared')));
    actions.append(button(tr('skills.form.cancel'), () => { editing = null; refreshPage(); }));
    const save = el('button', 'primary', tr(editing.saving ? 'skills.form.saving' : 'skills.form.save'));
    save.type = 'submit';
    save.disabled = editing.saving || Boolean(editing.loading);
    actions.append(save);
    f.append(actions);
    f.addEventListener('submit', (e) => { e.preventDefault(); saveSkill(); });
    return f;
  }

  async function saveSkill() {
    const draft = editing;
    if (!draft || draft.saving) return;
    const name = draft.name.trim();
    const errors = {};
    if (draft.isNew && (!NAME.test(name) || name.length > 64)) errors.name = tr(name ? 'skills.form.badName' : 'skills.form.needName');
    if (!draft.description.trim()) errors.description = tr('skills.form.needDescription');
    if (!draft.instructions.trim()) errors.instructions = tr('skills.form.needInstructions');
    draft.errors = errors;
    draft.error = '';
    if (Object.keys(errors).length) { refreshPage(); focusFirstError(); return; }
    draft.saving = true;
    refreshPage();
    const body = { description: draft.description, instructions: draft.instructions };
    try {
      const saved = draft.isNew
        ? await adminApi('POST', '/skills', { name, ...body })
        : await adminApi('PUT', `/skills/${encodeURIComponent(name)}/text`, body);
      texts.set(name, saved?.instructions ?? draft.instructions.trim());
      if (editing === draft) editing = null;
      toast(tr('skills.form.saved', { name }));
      await load(true);
      refreshPage();
    } catch (e) {
      draft.saving = false;
      // A skill of that name exists already: that is the name field's problem.
      if (draft.isNew && e.status === 409) draft.errors = { name: tr('skills.form.nameTaken', { name }) };
      else draft.error = e.message;
      refreshPage();
      if (draft.errors.name) focusFirstError();
    }
  }

  /** Put the caret in the first field with an error, so the user lands where the fix goes. */
  function focusFirstError() {
    document.querySelector('#skills-section .cedar-skill-form [aria-invalid="true"]')?.focus();
  }

  /** Delete, after asking: cedar moves the folder to `.deleted/` in the skills folder. */
  async function deleteSkill(name) {
    const skill = find(name);
    const files = Array.isArray(skill?.files) ? skill.files.length : 0;
    const ask = tr('skills.form.deleteConfirm', { name, files: tr('skills.files', { count: files + 1 }) });
    if (!(await cedarConfirm(ask, { ok: tr('skills.form.delete') }))) return;
    const draft = editing;
    if (draft) { draft.saving = true; draft.error = ''; refreshPage(); }
    try {
      await adminApi('DELETE', `/skills/${encodeURIComponent(name)}`);
      texts.delete(name);
      open.delete(name);
      if (editing === draft) editing = null;
      toast(tr('skills.form.deleted', { name }));
      await load(true);
      refreshPage();
    } catch (e) {
      if (draft) { draft.saving = false; draft.error = e.message; }
      refreshPage();
    }
  }

  // -- the folder, in the desktop app -----------------------------------------------------------

  const CHOOSE_PATH = '/__cedar-app/skills/choose';
  const SHOW_PATH = '/__cedar-app/skills/show';
  const SUGGESTED_PATH = '/__cedar-app/skills/suggested';
  let choosing = false;

  /** What the app said: `{ suggested }`, the folder it proposes for this computer. */
  const app = () => window.__CEDAR_APP_SKILLS__;

  /** Whether this page may pick the folder: in the app that runs the servers, for an admin. */
  const canChoose = () => Boolean(app()) && data && 'dir' in data && !data.turned_off;

  /** Asks the app for something; the answer comes through `fromApp`. */
  function ask(path) {
    choosing = true;
    refreshPage();
    location.assign(path);
  }

  function button(label, onClick, className = 'copy-btn') {
    const b = el('button', className, label);
    b.type = 'button';
    b.addEventListener('click', onClick);
    return b;
  }

  function folder() {
    const box = el('div', 'cedar-skill-folder');
    const main = el('div', 'cedar-skill-folder-main');
    main.append(el('span', 'cedar-set-row-name', tr('skills.folder.label')));
    const suggested = !data.dir && typeof app()?.suggested === 'string' ? app().suggested : '';
    main.append(data.dir
      ? el('code', 'cedar-skill-folder-path', data.dir)
      : el('span', 'cedar-set-note', tr('skills.folder.none')));
    if (suggested) {
      const line = el('span', 'cedar-set-note cedar-skill-folder-suggested', `${tr('skills.folder.suggested')} `);
      line.append(el('code', 'cedar-skill-folder-path', suggested));
      main.append(line);
    }
    const actions = el('div', 'cedar-skill-folder-actions');
    // Open folder: the folder in use, or the suggested one (the app makes it, without choosing it),
    // to put skills in.
    if (data.dir || suggested) actions.append(button(tr('skills.folder.show'), () => location.assign(SHOW_PATH)));
    const choose = button(
      tr(data.dir ? 'skills.folder.change' : 'skills.folder.choose'),
      () => ask(CHOOSE_PATH),
      data.dir || suggested ? 'copy-btn' : 'primary');
    actions.append(choose);
    if (suggested) actions.append(button(tr('skills.folder.useSuggested'), () => ask(SUGGESTED_PATH), 'primary'));
    for (const b of actions.querySelectorAll('button')) b.disabled = choosing;
    box.append(main, actions);
    return box;
  }

  /** What came of "Choose folder…": `{ dir }` (saved), `{ error }`, or `{ cancelled }`. */
  function fromApp(result) {
    choosing = false;
    if (result?.error) toast(tr('skills.folder.failed', { error: result.error }));
    if (result?.dir) {
      toast(tr('skills.folder.saved'));
      load(true).then(refreshPage);
    } else {
      refreshPage();
    }
  }

  function refreshPage() {
    if (typeof cedarSettingsShell === 'undefined' || cedarSettingsShell.current() !== 'skills') return;
    const section = document.getElementById('skills-section');
    if (section) render(section);
  }

  function render(section) {
    section.textContent = '';
    if (!data) {
      section.append(el('p', 'cedar-set-note', tr(failed ? 'skills.loadFailed' : 'skills.loading')));
      return;
    }
    const list = installed();
    if (data.turned_off) {
      section.append(el('p', 'cedar-set-note', tr('skills.turnedOff')));
      return;
    }
    if (canChoose()) {
      section.append(folder());
      if (!data.dir) {
        section.append(el('p', 'cedar-set-note', tr('skills.folder.hint')));
        return;
      }
    } else if (!data.enabled && !list.length) {
      section.append(cedarSettingsShell.ownerNote(tr('skills.none'), tr('skills.none.how')));
      return;
    }
    section.append(el('p', 'cedar-set-note cedar-skill-how', tr('skills.howTo')));
    if (editing && canWrite()) {
      section.append(form());
    } else if (canWrite()) {
      const bar = el('div', 'cedar-skill-toolbar');
      bar.append(button(tr('skills.new'), startNew));
      section.append(bar);
    }
    if (!list.length) section.append(el('p', 'cedar-set-note', tr(canWrite() ? 'skills.emptyWrite' : 'skills.empty')));
    const rows = el('div', 'cedar-skill-list');
    for (const skill of list) rows.append(row(skill, () => cedarSettingsShell.refresh('skills')));
    section.append(rows);
    if (data.left_out?.length) {
      const left = el('details', 'cedar-skill-left');
      left.append(el('summary', '', tr('skills.leftOut', { count: data.left_out.length })));
      const ul = el('ul');
      for (const l of data.left_out) ul.append(el('li', '', `${l.folder}: ${l.reason}`));
      left.append(ul);
      section.append(left);
    }
  }

  function summary() {
    if (failed) return null;
    if (!data) return null;
    const list = installed();
    if (!list.length) return tr('skills.summary.none');
    const on = list.filter((s) => s.enabled !== false).length;
    return tr('skills.summary.on', { on, count: list.length });
  }

  function bindSettings() {
    if (typeof cedarSettingsShell === 'undefined') return;
    const body = document.getElementById('settings-body');
    if (!body) return;
    if (!body.querySelector('.settings-page[data-page="skills"]')) {
      const section = el('section', 'settings-page');
      section.dataset.page = 'skills';
      section.id = 'skills-section';
      section.hidden = true;
      body.append(section);
    }
    cedarSettingsShell.register({
      id: 'skills',
      label: tr('skills.title'),
      title: tr('skills.title'),
      description: tr('skills.description'),
      // What is shown at once, then again as the server has it now.
      render(section) {
        render(section);
        load(true).then(() => { if (cedarSettingsShell.current() === 'skills') render(section); });
      },
      summary,
      footer: false,
    });
  }

  /** Start: `api(method, path, body)` as the page's other modules get it, and the message box. */
  function init(opts) {
    api = opts.api;
    toast = opts.toast || toast;
    authHeaders = opts.authHeaders || authHeaders;
    bindSettings();
    attach(opts.textarea);
    // The app says it can pick the folder once the page has loaded.
    window.addEventListener('cedar-app-skills', refreshPage);
    // Unlocking Settings -> Server shows New skill and Edit.
    document.addEventListener('cedar-admin-changed', refreshPage);
    load();
  }

  return { init, attach, invoked, needsTask, commands, paint, color, clearSent, load, fromApp };
})();
