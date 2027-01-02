'use strict';

// Settings → Credentials: the API keys, logins, cards and bank details the person keeps for
// Cedar to use (`/api/credentials`). The model never sees a value: Cedar types it into a page of
// the credential's own site, or sends it with a request to the credential's own host, and says in
// the activity log each time it did. The person can read one back while encryption at rest is on,
// for the password that unlocks Cedar; it is shown for a minute and kept nowhere.
//
// Before a value leaves this page it is sealed to the server's key (seal.js), where the browser
// can; the page says which way it went. Logins, cards and bank details are only taken while
// encryption at rest is on, and the page explains why and links to Settings → Encryption.

const cedarCredentials = (() => {
  let api = null;
  let toast = () => {};
  /** The last answer of GET /credentials, or null before the first. */
  let data = null;
  let loading = false;
  let error = '';
  /** Whether this browser can seal (null: not known yet). */
  let canSeal = null;
  /** The form that is open: { id (null for a new one), kind, scope, error, busy }. */
  let form = null;
  /** The activity log, once asked for: { entries, nextBefore, verdict, scope }. */
  let activity = null;
  let importing = null; // { error, result, busy }
  /** The values being read back: { id, busy, error, fields (once shown), timer }. */
  let reveal = null;
  const REVEALED_FOR_MS = 60000;
  // The uses the form offers; what else a credential has (`env`) stays as it is.
  const FORM_USES = ['type', 'request'];

  // What each kind keeps: `about` is shown (to the person and to Cedar), `fields` are secret.
  const KINDS = {
    api_key: { about: [], fields: [{ name: 'value', required: true }] },
    login: { about: ['username'], fields: [{ name: 'password', required: true }, { name: 'totp' }] },
    card: { about: ['holder'], fields: [{ name: 'number', required: true }, { name: 'expiry' }, { name: 'cvc' }] },
    bank: { about: ['holder', 'bank'], fields: [{ name: 'iban' }, { name: 'account' }, { name: 'pin' }] },
    note: { about: [], fields: [{ name: 'value', required: true, long: true }] },
  };
  const ORDER = ['api_key', 'login', 'card', 'bank', 'note'];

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

  const section = () => document.querySelector('.settings-page[data-page="credentials"]');

  function redraw() {
    const s = section();
    if (s) render(s);
    if (typeof cedarSettingsShell !== 'undefined') cedarSettingsShell.refresh('credentials');
  }

  async function load() {
    if (!api || loading) return;
    loading = true;
    error = '';
    try {
      data = await api('GET', '/credentials');
      if (canSeal === null) canSeal = typeof cedarSeal !== 'undefined' && (await cedarSeal.available());
    } catch (e) {
      error = e.message;
    } finally {
      loading = false;
      redraw();
    }
  }

  /** `values` ({field: text}) as a request carries them: sealed where this browser can. */
  async function carried(values, key = 'fields') {
    if (!Object.keys(values).length) return {};
    if (canSeal) {
      const sealingKey = await api('GET', '/credentials/sealing-key');
      try {
        return { sealed: await cedarSeal.seal(sealingKey, { [key]: key === 'fields' ? values : values.data }) };
      } catch {
        // The page says that values are sealed, so one that can't be is not sent in the clear.
        throw new Error(tr('credentials.sealFailed'));
      }
    }
    return key === 'fields' ? { fields: values } : { data: values.data };
  }

  // -- the list ---------------------------------------------------------------------------------

  const title = (c) => c.label || c.name;

  /** A field's or a note's name in the person's language, or as it is saved when it has none. */
  function named(prefix, key) {
    const text = tr(`${prefix}.${key}`);
    return text === `${prefix}.${key}` ? key : text;
  }

  function usedLine(c) {
    const parts = [];
    const hosts = c.policy.hosts || [];
    const ways = (c.policy.uses || []).map((u) => tr(`credentials.use.${u}`));
    if (!ways.length) parts.push(tr('credentials.row.notUsed'));
    else if (hosts.length) parts.push(tr('credentials.row.usedOn', { ways: ways.join(', '), hosts: hosts.join(', ') }));
    else parts.push(tr('credentials.row.noHosts'));
    parts.push(tr(`credentials.approval.${c.policy.approval}.short`));
    return parts.join(' · ');
  }

  function row(c) {
    const item = el('div', 'cedar-cred-row');
    const main = el('div', 'cedar-cred-main');
    const head = el('div', 'cedar-cred-head');
    head.append(el('span', 'cedar-cred-title', title(c)), el('span', 'cedar-set-badge', tr(`credentials.kind.${c.kind}`)));
    if (c.scope === 'server') head.append(el('span', 'cedar-set-badge', tr('credentials.scope.server')));
    if (c.expires_at && c.expires_at < Date.now()) head.append(el('span', 'cedar-set-badge warn', tr('credentials.expired')));
    main.append(head);
    const about = Object.entries(c.about || {}).map(([k, v]) => `${named('credentials.about', k)}: ${v}`);
    const kept = tr('credentials.row.keeps', { fields: c.fields.map((f) => named('credentials.field', f)).join(', ') });
    main.append(el('div', 'cedar-cred-sub', [...about, kept].join(' · ')));
    main.append(el('div', 'cedar-cred-sub', usedLine(c)));
    const used = c.last_used_at
      ? tr('credentials.row.lastUsed', { when: new Date(c.last_used_at).toLocaleString(cedarI18n.locale, { dateStyle: 'medium', timeStyle: 'short' }) })
      : tr('credentials.row.neverUsed');
    main.append(el('div', 'cedar-cred-sub', `${tr('credentials.row.name', { name: c.name })} · ${used}`));
    item.append(main);

    const mayChange = c.scope !== 'server' || data.can_manage_server;
    const acts = el('div', 'cedar-cred-acts');
    if (mayChange) {
      acts.append(button(tr('credentials.edit'), () => openForm(c)));
      // Without encryption there is no password that proves the person may read it.
      if (data.encrypted) {
        const show = button(tr('credentials.reveal'), () => (reveal?.id === c.id ? hide() : openReveal(c)));
        show.setAttribute('aria-expanded', String(reveal?.id === c.id));
        acts.append(show);
      }
      if (c.policy.approval === 'first') {
        const again = button(tr('credentials.askAgain'), () => forget(c));
        again.title = tr('credentials.askAgain.hint');
        acts.append(again);
      }
      acts.append(button(tr('credentials.delete'), () => remove(c), 'copy-btn danger'));
    }
    item.append(acts);
    if (reveal?.id !== c.id) return item;
    const both = el('div', 'cedar-cred-open');
    both.append(item, revealView(c));
    return both;
  }

  // -- reading values back ------------------------------------------------------------------------

  function hide() {
    clearTimeout(reveal?.timer);
    reveal = null;
    redraw();
  }

  function openReveal(c) {
    clearTimeout(reveal?.timer);
    reveal = { id: c.id, busy: false, error: '', fields: null };
    form = null;
    redraw();
    section()?.querySelector('.cedar-cred-reveal input')?.focus();
  }

  /** A recovery key's shape: 52 letters and digits of base32, however they are grouped. */
  const likeRecoveryKey = (text) => /^[A-Z2-7]{52}$/i.test(text.replace(/[^A-Za-z0-9]/g, ''));

  async function readBack(c, secret) {
    const mine = reveal;
    mine.busy = true;
    mine.error = '';
    redraw();
    const ask = (proof) => api('POST', `/credentials/${c.id}/reveal`, proof);
    try {
      let answer;
      try {
        answer = await ask({ password: secret });
      } catch (e) {
        // Each try counts as a guess, so only what could be a recovery key is tried as one.
        if (e.code !== 'wrong_credential' || !likeRecoveryKey(secret)) throw e;
        answer = await ask({ recovery_key: secret });
      }
      if (reveal !== mine) return; // closed meanwhile
      mine.fields = answer.fields || {};
      mine.timer = setTimeout(() => { if (reveal === mine) hide(); }, REVEALED_FOR_MS);
      // The log now says so too.
      if (activity) loadActivity(false);
    } catch (e) {
      mine.error = e.code === 'wrong_credential' ? tr('credentials.reveal.wrong') : e.message;
    }
    if (reveal !== mine) return;
    mine.busy = false;
    redraw();
    section()?.querySelector(mine.fields ? '.cedar-cred-reveal button' : '.cedar-cred-reveal input')?.focus();
  }

  function revealView(c) {
    const f = el('form', 'cedar-cred-form cedar-cred-reveal');
    f.append(el('div', 'cedar-cred-form-title', tr('credentials.reveal.title', { title: title(c) })));
    if (reveal.fields) {
      const values = el('dl', 'cedar-cred-values');
      for (const [name, value] of Object.entries(reveal.fields)) {
        const label = named('credentials.field', name);
        const copy = button(tr('credentials.reveal.copy', { field: label }), async () => {
          try { await navigator.clipboard.writeText(value); toast(tr('credentials.reveal.copied')); } catch { toast(tr('credentials.reveal.copyFailed')); }
        });
        const dd = el('dd');
        dd.append(el('code', '', value), copy);
        values.append(el('dt', '', label), dd);
      }
      const acts = el('div', 'cedar-cred-form-acts');
      acts.append(button(tr('credentials.reveal.hide'), hide), el('span', 'cedar-cred-sub', tr('credentials.reveal.note')));
      f.append(values, acts);
      f.addEventListener('submit', (e) => e.preventDefault());
      return f;
    }
    f.append(el('p', 'cedar-set-note', tr('credentials.reveal.text')));
    const secret = input('unlock', '', { secret: true });
    secret.autocomplete = 'current-password';
    secret.disabled = reveal.busy;
    f.append(field(tr('credentials.reveal.label'), secret));
    if (reveal.error) {
      const wrong = el('p', 'cedar-set-error', reveal.error);
      wrong.setAttribute('role', 'alert');
      f.append(wrong);
    }
    const go = el('button', 'copy-btn primary', tr(reveal.busy ? 'credentials.reveal.busy' : 'credentials.reveal.go'));
    go.type = 'submit';
    go.disabled = reveal.busy;
    const acts = el('div', 'cedar-cred-form-acts');
    acts.append(go, button(tr('credentials.cancel'), hide));
    f.append(acts);
    f.addEventListener('submit', (e) => {
      e.preventDefault();
      if (!reveal.busy && secret.value) readBack(c, secret.value);
    });
    return f;
  }

  async function remove(c) {
    if (!(await cedarConfirm(tr('credentials.deleteConfirm', { title: title(c) }), { ok: tr('credentials.delete') }))) return;
    try {
      await api('DELETE', `/credentials/${c.id}`);
      toast(tr('credentials.deleted'));
    } catch (e) {
      toast(e.message);
    }
    load();
  }

  async function forget(c) {
    try {
      await api('DELETE', `/credentials/${c.id}/grants`);
      toast(tr('credentials.askAgain.done', { title: title(c) }));
    } catch (e) {
      toast(e.message);
    }
  }

  // -- the form ---------------------------------------------------------------------------------

  function openForm(c) {
    clearTimeout(reveal?.timer);
    reveal = null;
    form = c
      ? { id: c.id, kind: c.kind, scope: c.scope, current: c, error: '', busy: false }
      : { id: null, kind: 'api_key', scope: 'mine', current: null, error: '', busy: false };
    redraw();
    section()?.querySelector('.cedar-cred-form input, .cedar-cred-form select')?.focus();
  }

  function field(labelText, control, help) {
    const wrap = el('label', 'cedar-set-field cedar-cred-field');
    wrap.append(el('span', 'cedar-set-field-head', labelText), control);
    if (help) wrap.append(el('span', 'cedar-set-field-note', help));
    return wrap;
  }

  function input(name, value = '', opts = {}) {
    const i = el(opts.long ? 'textarea' : 'input', 'settings-input');
    i.name = name;
    if (!opts.long) i.type = opts.secret ? 'password' : 'text';
    i.value = value;
    i.autocomplete = opts.secret ? 'new-password' : 'off';
    i.spellcheck = false;
    if (opts.placeholder) i.placeholder = opts.placeholder;
    return i;
  }

  function select(name, options, value) {
    const s = el('select', 'settings-input');
    s.name = name;
    for (const [v, label, disabled] of options) {
      const o = el('option', '', label);
      o.value = v;
      o.disabled = !!disabled;
      s.append(o);
    }
    s.value = value;
    return s;
  }

  /** The name Cedar calls a credential by, from what the person called it. */
  function nameFrom(text) {
    return text.toLowerCase().normalize('NFKD').replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 48);
  }

  function formView() {
    const editing = !!form.id;
    const c = form.current;
    const kind = KINDS[form.kind];
    const f = el('form', 'cedar-set-block cedar-cred-form');
    f.noValidate = true;
    f.append(el('div', 'cedar-set-block-head cedar-cred-form-title', tr(editing ? 'credentials.form.editTitle' : 'credentials.form.newTitle', { title: c ? title(c) : '' })));

    if (!editing) {
      const kinds = ORDER.map((k) => {
        const locked = !data.encrypted && data.kinds?.find((x) => x.id === k)?.needs_encryption;
        return [k, locked ? tr('credentials.kind.locked', { kind: tr(`credentials.kind.${k}`) }) : tr(`credentials.kind.${k}`), locked];
      });
      const pick = select('kind', kinds, form.kind);
      pick.addEventListener('change', () => { form.kind = pick.value; form.error = ''; redraw(); });
      f.append(field(tr('credentials.form.kind'), pick, tr(`credentials.kind.${form.kind}.help`)));
    }

    const label = input('label', c?.label || '', { placeholder: tr(`credentials.form.label.placeholder.${form.kind}`) });
    f.append(field(tr('credentials.form.label'), label));

    for (const key of kind.about) {
      f.append(field(tr(`credentials.about.${key}`), input(`about:${key}`, c?.about?.[key] || ''), tr('credentials.form.aboutHelp')));
    }
    for (const spec of kind.fields) {
      const has = c?.fields?.includes(spec.name);
      const control = input(`field:${spec.name}`, '', {
        secret: !spec.long,
        long: spec.long,
        placeholder: has ? tr('credentials.form.kept') : (spec.required ? '' : tr('credentials.form.optional')),
      });
      const help = tr(`credentials.field.${spec.name}.help`);
      f.append(field(tr(`credentials.field.${spec.name}`), control, help === `credentials.field.${spec.name}.help` ? '' : help));
    }

    const hosts = input('hosts', (c?.policy.hosts || []).join(', '), { placeholder: form.kind === 'api_key' ? 'api.example.com' : 'example.com' });
    f.append(field(tr('credentials.form.hosts'), hosts, tr('credentials.form.hostsHelp')));

    const defaults = data.kinds?.find((x) => x.id === form.kind) || { uses: [], approval: 'first' };
    const uses = new Set(c?.policy.uses || defaults.uses);
    const ways = el('div', 'cedar-cred-ways');
    for (const way of FORM_USES) {
      const check = el('label', 'cedar-set-check');
      const box = el('input');
      box.type = 'checkbox';
      box.name = `use:${way}`;
      box.checked = uses.has(way);
      const text = el('span');
      text.append(document.createTextNode(tr(`credentials.use.${way}.label`)), el('small', '', tr(`credentials.use.${way}.help`)));
      check.append(box, text);
      ways.append(check);
    }
    f.append(field(tr('credentials.form.uses'), ways));

    const approval = select('approval', ['always', 'first', 'never'].map((a) => [a, tr(`credentials.approval.${a}`)]), c?.policy.approval || defaults.approval);
    f.append(field(tr('credentials.form.approval'), approval, tr('credentials.form.approvalHelp')));

    // HTTP Basic is set through the API; the form leaves it as it is.
    if (form.kind === 'api_key' && c?.policy.inject !== 'basic') {
      const inject = c?.policy.inject || { header: { name: 'Authorization', prefix: 'Bearer ' } };
      const how = inject.query ? 'query' : 'header';
      const more = el('details', 'cedar-cred-more');
      more.append(el('summary', '', tr('credentials.form.inject')));
      const grid = el('div', 'cedar-cred-grid');
      grid.append(
        field(tr('credentials.form.inject.how'), select('inject', [['header', tr('credentials.form.inject.header')], ['query', tr('credentials.form.inject.query')]], how)),
        field(tr('credentials.form.inject.name'), input('inject:name', inject.header?.name || inject.query?.name || 'Authorization')),
        field(tr('credentials.form.inject.prefix'), input('inject:prefix', inject.header ? (inject.header.prefix ?? '') : ''), tr('credentials.form.inject.prefixHelp')),
      );
      more.append(grid);
      more.open = !!c?.policy.inject;
      f.append(more);
    }

    if (!editing && data.can_manage_server) {
      const check = el('label', 'cedar-set-check');
      const box = el('input');
      box.type = 'checkbox';
      box.name = 'server';
      const text = el('span');
      text.append(document.createTextNode(tr('credentials.form.server')), el('small', '', tr('credentials.form.serverHelp')));
      check.append(box, text);
      f.append(check);
    }

    f.append(el('p', 'cedar-set-note', tr(canSeal ? 'credentials.sealed' : 'credentials.notSealed')));
    if (form.error) f.append(el('p', 'cedar-set-error', form.error));
    const acts = el('div', 'cedar-cred-form-acts');
    const saveBtn = el('button', 'copy-btn primary', tr(form.busy ? 'credentials.saving' : 'credentials.save'));
    saveBtn.type = 'submit';
    saveBtn.disabled = form.busy;
    acts.append(saveBtn, button(tr('credentials.cancel'), () => { form = null; redraw(); }));
    f.append(acts);
    f.addEventListener('submit', (e) => { e.preventDefault(); save(f); });
    return f;
  }

  async function save(f) {
    if (form.busy) return;
    const get = (name) => f.elements[name]?.value ?? '';
    const kind = KINDS[form.kind];
    const editing = !!form.id;
    const values = {};
    for (const spec of kind.fields) {
      const v = get(`field:${spec.name}`);
      if (v.trim()) values[spec.name] = spec.long ? v : v.trim();
      else if (spec.required && !editing) {
        form.error = tr('credentials.form.missing', { field: tr(`credentials.field.${spec.name}`) });
        return redraw();
      }
    }
    if (!editing && !Object.keys(values).length) {
      form.error = tr('credentials.form.noValue');
      return redraw();
    }
    const label = get('label').trim();
    const name = editing ? form.current.name : nameFrom(label);
    if (!editing && !name) {
      form.error = tr('credentials.form.noLabel');
      return redraw();
    }
    // What the form doesn't show (an import's address and notes) stays.
    const about = { ...form.current?.about };
    for (const key of kind.about) about[key] = get(`about:${key}`).trim();
    const policy = {
      hosts: get('hosts').split(/[\s,]+/).map((h) => h.trim()).filter(Boolean),
      uses: [
        ...FORM_USES.filter((way) => f.elements[`use:${way}`]?.checked),
        ...(form.current?.policy.uses || []).filter((way) => !FORM_USES.includes(way)),
      ],
      approval: get('approval'),
    };
    if (form.kind === 'api_key') {
      const injectName = get('inject:name').trim();
      if (injectName) policy.inject = get('inject') === 'query' ? { query: { name: injectName } } : { header: { name: injectName, prefix: get('inject:prefix') } };
    }
    if (policy.uses.length && !policy.hosts.length) {
      form.error = tr('credentials.form.noHosts');
      return redraw();
    }
    form.busy = true;
    form.error = '';
    // Kept as typed while the request is out, so an error doesn't empty the form.
    const typed = new FormData(f);
    redraw();
    try {
      const body = { label, about, policy, ...(await carried(values)) };
      if (editing) {
        await api('PATCH', `/credentials/${form.id}`, body);
      } else {
        Object.assign(body, { kind: form.kind, name });
        if (f.elements.server?.checked) body.scope = 'server';
        await api('POST', '/credentials', body);
      }
      form = null;
      toast(tr('credentials.savedToast'));
      await load();
    } catch (e) {
      form.busy = false;
      form.error = e.message;
      redraw();
      const again = section()?.querySelector('.cedar-cred-form');
      if (again) for (const [k, v] of typed.entries()) { const c = again.elements[k]; if (c && c.type !== 'checkbox') c.value = v; }
    }
  }

  // -- activity ---------------------------------------------------------------------------------

  async function loadActivity(more) {
    const scope = activity?.scope || 'mine';
    try {
      const before = more && activity?.nextBefore ? `&before=${activity.nextBefore}` : '';
      const body = await api('GET', `/credentials/log?scope=${scope}${before}`);
      const entries = more ? activity.entries.concat(body.entries) : body.entries;
      activity = { ...activity, scope, entries, nextBefore: body.entries.length >= 50 ? body.next_before : null, error: '' };
    } catch (e) {
      activity = { ...(activity || { entries: [] }), scope, error: e.message };
    }
    redraw();
  }

  async function verify() {
    try {
      activity.verdict = await api('GET', '/credentials/log/verify');
    } catch (e) {
      activity.verdict = { ok: false, problem: e.message };
    }
    redraw();
  }

  function activityView() {
    const block = el('div', 'cedar-set-block');
    const head = el('div', 'cedar-set-block-head');
    head.append(el('span', '', tr('credentials.activity.title')));
    const acts = el('div', 'cedar-cred-acts');
    if (!activity) {
      acts.append(button(tr('credentials.activity.show'), () => { activity = { entries: [], scope: 'mine' }; loadActivity(false); }));
    } else {
      if (data.can_manage_server) {
        const other = activity.scope === 'server' ? 'mine' : 'server';
        acts.append(button(tr(`credentials.activity.scope.${other}`), () => { activity = { entries: [], scope: other }; loadActivity(false); }));
      }
      acts.append(button(tr('credentials.activity.verify'), verify), button(tr('credentials.activity.hide'), () => { activity = null; redraw(); }));
    }
    head.append(acts);
    block.append(head, el('p', 'cedar-set-note', tr('credentials.activity.what')));
    if (!activity) return block;
    if (activity.error) block.append(el('p', 'cedar-set-error', activity.error));
    if (activity.verdict) {
      const v = activity.verdict;
      block.append(el('p', v.ok ? 'cedar-set-note cedar-cred-ok' : 'cedar-set-error', v.ok
        ? tr('credentials.activity.verified', { count: v.entries, signed: v.signed_through ?? 0, signature: v.signature || '' })
        : tr('credentials.activity.broken', { problem: v.problem || '' })));
    }
    if (!activity.entries.length) {
      block.append(el('p', 'cedar-set-note', tr('credentials.activity.empty')));
      return block;
    }
    const table = el('table', 'cedar-cred-log');
    for (const e of activity.entries) {
      const r = el('tr');
      const d = e.detail || {};
      const where = [d.tool, d.host].filter(Boolean).join(' → ');
      r.append(
        el('td', 'cedar-cred-when', new Date(e.at).toLocaleString(cedarI18n.locale, { dateStyle: 'short', timeStyle: 'medium' })),
        el('td', '', e.credential),
        el('td', '', named('credentials.event', e.event)),
        el('td', 'cedar-cred-sub', e.event === 'refused' ? (d.why || where) : where),
      );
      if (e.event === 'refused') r.className = 'cedar-cred-refused';
      table.append(r);
    }
    block.append(table);
    if (activity.nextBefore) block.append(button(tr('credentials.activity.more'), () => loadActivity(true)));
    return block;
  }

  // -- import -----------------------------------------------------------------------------------

  function importView() {
    const more = el('details', 'cedar-set-block cedar-cred-import');
    more.open = !!importing;
    more.append(el('summary', '', tr('credentials.import.title')));
    more.append(el('p', 'cedar-set-note', tr('credentials.import.what')));
    if (!data.encrypted) {
      more.append(el('p', 'cedar-set-note cedar-set-warn', tr('credentials.import.needsEncryption')));
      return more;
    }
    const format = select('format', [['bitwarden', 'Bitwarden (JSON, CSV)'], ['1password', '1Password (CSV)'], ['csv', tr('credentials.import.csv')]], 'bitwarden');
    const file = el('input');
    file.type = 'file';
    file.accept = '.json,.csv,application/json,text/csv';
    const go = button(tr(importing?.busy ? 'credentials.import.busy' : 'credentials.import.go'), async () => {
      const chosen = file.files?.[0];
      if (!chosen) return;
      importing = { busy: true };
      go.disabled = true;
      try {
        const text = await chosen.text();
        const result = await api('POST', '/credentials/import', { format: format.value, ...(await carried({ data: text }, 'data')) });
        importing = { result };
      } catch (e) {
        importing = { error: e.message };
      }
      await load();
    }, 'copy-btn primary');
    const bar = el('div', 'cedar-cred-acts');
    bar.append(format, file, go);
    more.append(bar);
    if (importing?.error) more.append(el('p', 'cedar-set-error', importing.error));
    if (importing?.result) {
      const { imported = [], skipped = [] } = importing.result;
      more.append(el('p', 'cedar-set-note cedar-cred-ok', tr('credentials.import.done', { count: imported.length })));
      if (skipped.length) {
        const list = el('ul', 'cedar-cred-skipped');
        for (const s of skipped.slice(0, 50)) list.append(el('li', '', `${s.title}: ${s.reason}`));
        more.append(el('p', 'cedar-set-note', tr('credentials.import.skipped', { count: skipped.length })), list);
      }
      more.append(el('p', 'cedar-set-note', tr('credentials.import.after')));
    }
    return more;
  }

  // -- the page ---------------------------------------------------------------------------------

  function encryptionNote() {
    const box = el('div', 'cedar-cred-notice');
    box.append(el('strong', '', tr('credentials.encryption.title')));
    // The server's own words on why, so every client says the same.
    box.append(el('p', 'cedar-set-note', data.encryption_required || tr('credentials.encryption.why')));
    const go = button(tr('credentials.encryption.open'), () => cedarSettingsShell.go('security'), 'copy-btn primary');
    box.append(go);
    return box;
  }

  function render(s) {
    s.replaceChildren();
    s.append(el('p', 'cedar-set-note', tr('credentials.what')));
    if (error) s.append(el('p', 'cedar-set-error', tr('credentials.loadFailed', { error })));
    if (!data) {
      if (loading) s.append(el('p', 'cedar-set-note', tr('credentials.loading')));
      return;
    }
    if (data.supported === false) {
      s.append(el('p', 'cedar-set-note cedar-set-warn', tr('credentials.oldServer')));
      return;
    }
    if (!data.available) {
      const box = el('div', 'cedar-cred-notice');
      box.append(el('strong', '', tr('credentials.unavailable.title')), el('p', 'cedar-set-note', tr('credentials.unavailable')));
      box.append(button(tr('credentials.encryption.open'), () => cedarSettingsShell.go('security'), 'copy-btn primary'));
      s.append(box);
      return;
    }
    if (!data.encrypted) s.append(encryptionNote());

    const list = data.credentials || [];
    const mine = list.filter((c) => c.scope !== 'server');
    const shared = list.filter((c) => c.scope === 'server');
    if (!form) {
      const bar = el('div', 'cedar-cred-bar');
      bar.append(button(tr('credentials.add'), () => openForm(null), 'copy-btn primary'));
      s.append(bar);
    } else if (!form.id) {
      s.append(formView());
    }
    if (!list.length && !form) s.append(el('p', 'cedar-set-note cedar-cred-empty', tr('credentials.empty')));
    const group = (heading, items, note) => {
      if (!items.length) return;
      const block = el('div', 'cedar-cred-group');
      block.append(el('div', 'cedar-cred-group-head', heading));
      if (note) block.append(el('p', 'cedar-set-note', note));
      for (const c of items) {
        block.append(form?.id === c.id ? formView() : row(c));
      }
      s.append(block);
    };
    group(tr('credentials.group.mine'), mine);
    group(tr('credentials.group.server'), shared, tr(data.can_manage_server ? 'credentials.group.server.admin' : 'credentials.group.server.note'));

    s.append(activityView(), importView());
    s.append(el('p', 'cedar-set-note cedar-cred-foot', tr('credentials.how', { sealing: data.sealing || '' })));
  }

  function summary() {
    if (!data) return null;
    if (data.supported === false) return tr('credentials.summary.unsupported');
    if (!data.available) return { text: tr('credentials.summary.unavailable'), kind: 'warn' };
    const count = (data.credentials || []).length;
    return count ? tr('credentials.summary.count', { count }) : tr('credentials.summary.none');
  }

  function bindSettings() {
    if (typeof cedarSettingsShell === 'undefined') return;
    const body = document.getElementById('settings-body');
    if (!body) return;
    if (!body.querySelector('.settings-page[data-page="credentials"]')) {
      const s = el('section', 'settings-page');
      s.dataset.page = 'credentials';
      s.id = 'credentials-section';
      s.hidden = true;
      body.append(s);
    }
    cedarSettingsShell.register({
      id: 'credentials',
      label: tr('credentials.title'),
      title: tr('credentials.title'),
      description: tr('credentials.description'),
      render(s) {
        render(s);
        // An open form is left alone: loading again would empty what was typed.
        if (!loading && !form && !reveal) load();
      },
      summary,
      footer: false,
    });
  }

  /** Start: `api(method, path, body)` as the page's other modules get it. */
  function init(opts) {
    api = opts.api;
    toast = opts.toast || toast;
    bindSettings();
  }

  return { init };
})();
