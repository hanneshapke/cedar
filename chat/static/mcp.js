'use strict';

// The MCP servers page of Settings (framed by settings-shell.js, id `mcp`): the MCP servers an
// admin connects to Cedar, and the review of their tools. Everything here goes through
// /api/integrations/mcp*, with the admin token Settings -> Server unlocks; cedar-chat passes the
// calls to cedar's /v1/admin/mcp. A tool reaches the model only once approved here, and comes back
// here when its definition changes.
//
// Without the admin token the page is read-only: the servers and the approved tools the agent
// may use, from cedar's tool catalog (/api/tools, which any user reads), so a user sees what
// is connected without seeing addresses, headers or the review.
//
// The app hands over its helpers through cedarMcp.init():
//
//   api(method, path, body) -> Promise<json>   the app's /api client (sends the access token)
//   toast(message)                             a short notice
//   authHeaders() -> {Authorization?}          the access token's header, for the admin calls

const cedarMcp = (() => {
  const LINT_RULES = ['hidden_instructions', 'override_phrases', 'urls', 'other_tools', 'invisible_chars', 'long_description'];
  let deps = null;
  let info = null;  // /api/integrations/mcp, as last loaded
  let shared = null;  // without the admin token: { available, servers: [{ id, label, status, tools }] }
  let section = null;
  let reviewing = null;  // the id of the server whose tools are shown
  let serverList = null;  // the list of servers on the page, redrawn after a review changes counts
  let renders = 0;  // each render's number: one that a later render overtook drops what it drew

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

  const note = (text, className = 'cedar-set-note') => el('p', className, text);
  const shell = () => (typeof cedarSettingsShell !== 'undefined' ? cedarSettingsShell : null);

  /** The admin token Settings -> Server unlocked, from settings.js (which also keeps it where
   * sessionStorage is unavailable). */
  const adminToken = () => (typeof cedarSettings !== 'undefined' ? cedarSettings.adminToken() : '');

  async function adminApi(method, path, body) {
    const headers = { ...(deps.authHeaders ? deps.authHeaders() : {}), 'X-Admin-Token': adminToken() };
    if (body !== undefined) headers['Content-Type'] = 'application/json';
    const res = await fetch(`/api/integrations/mcp${path}`, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
    if (res.status === 204) return null;
    const data = await res.json().catch(() => null);
    if (!res.ok) throw new Error(data?.error?.message || tr('settings.requestFailed', { status: res.status }));
    return data;
  }

  const seg = (s) => `/${encodeURIComponent(s)}`;

  async function attempt(work) {
    try { return await work(); } catch (e) { deps.toast(e.message); return undefined; }
  }

  // -- the list ----------------------------------------------------------------------------------

  function statusPill(server) {
    const key = server.enabled ? `mcp.status.${server.status || 'unchecked'}` : 'mcp.status.disabled';
    const pill = el('span', `cedar-mcp-status ${server.status || ''}`, tr(key));
    if (server.last_error) pill.title = server.last_error;
    return pill;
  }

  function serverRow(server) {
    const row = el('div', 'cedar-set-tool cedar-mcp-server');
    const head = el('div', 'cedar-mcp-head');
    head.append(el('strong', '', server.label), el('code', '', server.id), statusPill(server));
    if (server.era) head.append(el('small', '', server.era));
    if (server.source === 'file') head.append(el('span', 'cedar-set-warn', tr('mcp.source.file')));
    row.append(head);
    // cedar counts a changed tool among the pending ones too: each tool is told once here.
    const raw = server.counts || {};
    const c = { ...raw, pending: (raw.pending || 0) - (raw.changed || 0) };
    const counts = ['approved', 'pending', 'changed', 'blocked']
      .filter((k) => k === 'approved' || c[k] > 0)
      .map((k) => tr(`mcp.count.${k}`, { count: c[k] || 0 }));
    row.append(el('small', 'cedar-mcp-counts', counts.join(' · ')));
    const acts = el('div', 'cedar-set-inline');
    acts.append(button(tr('mcp.review.title', { server: server.label }), () => { reviewing = server.id; render(); }));
    if (server.source !== 'file') acts.append(button(tr('mcp.edit'), () => { render(server); }));
    acts.append(button(tr('mcp.refresh'), async () => {
      if (await attempt(() => adminApi('POST', `${seg(server.id)}/refresh`)) !== undefined) await changed();
    }));
    if (server.source !== 'file') {
      acts.append(button(tr('mcp.delete'), async () => {
        if (!(await cedarConfirm(tr('mcp.deleteConfirm', { server: server.label }), { ok: tr('mcp.delete') }))) return;
        if (await attempt(() => adminApi('DELETE', seg(server.id))) !== undefined) { reviewing = null; await changed(); }
      }));
    }
    row.append(acts);
    return row;
  }

  // -- the form ----------------------------------------------------------------------------------

  function field(labelKey, input) {
    const l = el('label', 'cedar-set-field');
    l.append(el('span', '', tr(labelKey)), input);
    return l;
  }

  function input(value, type = 'text') {
    const i = el('input');
    i.type = type;
    i.value = value || '';
    i.autocomplete = 'off';
    i.spellcheck = false;
    return i;
  }

  /** Add a server, or change `server`. A saved header's value is shown as its last four characters
   * and sent as null (keep it) unless retyped. */
  function serverForm(server) {
    const form = el('form', 'cedar-set-endpoint cedar-mcp-form');
    form.append(el('h3', '', server ? server.label : tr('mcp.add')));
    const id = input(server?.id);
    id.disabled = !!server;
    const label = input(server?.label);
    const url = input(server?.url, 'url');
    const tools = input((server?.tools || ['*']).join(', '));
    const approvals = el('select');
    for (const a of ['writes', 'always']) {
      const o = el('option', '', tr(`mcp.approvals.${a}`));
      o.value = a;
      approvals.append(o);
    }
    approvals.value = server?.approvals || 'writes';
    const enabled = el('input');
    enabled.type = 'checkbox';
    enabled.checked = server ? server.enabled : true;
    const enabledField = el('label', 'cedar-set-check');
    enabledField.append(enabled, el('span', '', tr('mcp.field.enabled')));
    form.append(field('mcp.field.id', id), field('mcp.field.label', label), field('mcp.field.url', url));

    const headerBox = el('div', 'cedar-mcp-headers');
    const rows = [];
    const addHeader = (name = '', saved = null) => {
      const r = el('div', 'cedar-set-inline');
      const n = input(name);
      n.placeholder = 'authorization';
      const v = input('', 'password');
      v.placeholder = saved ? `••••${saved}` : '';
      const remove = button('✕', () => { r.remove(); rows.splice(rows.indexOf(entry), 1); });
      remove.setAttribute('aria-label', tr('mcp.header.remove'));
      n.setAttribute('aria-label', tr('mcp.header.name'));
      v.setAttribute('aria-label', tr('mcp.header.value'));
      r.append(n, v, remove);
      const entry = { n, v, saved };
      rows.push(entry);
      headerBox.append(r);
    };
    for (const h of server?.headers || []) addHeader(h.name, h.last4 || '');
    form.append(field('mcp.field.headers', headerBox), button(`+ ${tr('mcp.header.add')}`, () => addHeader()));
    form.append(field('mcp.field.tools', tools), field('mcp.field.approvals', approvals), enabledField);

    const headers = (forProbe) => {
      const out = {};
      for (const { n, v, saved } of rows) {
        const name = n.value.trim();
        if (!name) continue;
        if (v.value) out[name] = v.value;
        else if (saved !== null && !forProbe) out[name] = null;
      }
      return out;
    };
    const result = el('p', 'cedar-set-note');
    const acts = el('div', 'cedar-set-inline');
    acts.append(button(tr('mcp.test'), async () => {
      result.textContent = '';
      const found = await attempt(() => adminApi('POST', '/probe', { url: url.value.trim(), headers: headers(true) }));
      if (!found) return;
      const s = found.server || {};
      const version = [s.name || s.server_name, s.version || s.server_version, s.era].filter(Boolean).join(' ');
      result.textContent = tr('mcp.test.ok', { version, count: (found.tools || []).length });
    }));
    const save = button(tr('mcp.save'), async () => {
      const body = {
        label: label.value.trim(),
        url: url.value.trim(),
        headers: headers(false),
        tools: tools.value.split(',').map((t) => t.trim()).filter(Boolean),
        approvals: approvals.value,
        enabled: enabled.checked,
      };
      const target = server ? server.id : id.value.trim();
      if (await attempt(() => adminApi('PUT', seg(target), body)) !== undefined) { reviewing = target; await changed(); }
    }, 'primary');
    acts.append(save);
    if (server) acts.append(button(tr('handover.cancel'), () => render()));
    form.append(acts, result);
    form.addEventListener('submit', (e) => { e.preventDefault(); save.click(); });
    return form;
  }

  // -- the review --------------------------------------------------------------------------------

  /**
   * The longest common subsequence of `a` and `b`, as steps: ['same', x], ['del', x] (only in `a`)
   * and ['add', x] (only in `b`), in order. A line added in the middle marks only that line.
   */
  function steps(a, b) {
    const n = a.length;
    const m = b.length;
    const len = Array.from({ length: n + 1 }, () => new Array(m + 1).fill(0));
    for (let i = n - 1; i >= 0; i--) {
      for (let j = m - 1; j >= 0; j--) len[i][j] = a[i] === b[j] ? len[i + 1][j + 1] + 1 : Math.max(len[i + 1][j], len[i][j + 1]);
    }
    const out = [];
    let i = 0;
    let j = 0;
    while (i < n && j < m) {
      if (a[i] === b[j]) { out.push(['same', a[i]]); i++; j++; }
      else if (len[i + 1][j] >= len[i][j + 1]) out.push(['del', a[i++]]);
      else out.push(['add', b[j++]]);
    }
    while (i < n) out.push(['del', a[i++]]);
    while (j < m) out.push(['add', b[j++]]);
    return out;
  }

  /** A description's words, old and new: the removed ones struck out, the added ones marked. */
  function wordDiff(before, after) {
    const words = (text) => String(text || '').split(/(\s+)/).filter(Boolean);
    const p = el('p', 'cedar-mcp-words');
    for (const [kind, word] of steps(words(before), words(after))) {
      p.append(kind === 'same' ? document.createTextNode(word) : el(kind === 'del' ? 'del' : 'ins', '', word));
    }
    return p;
  }

  /** Two definitions side by side, each line only in one of them marked; a changed description
   * word by word as well, since it is one long line. */
  function diff(before, after) {
    const a = JSON.stringify(before, null, 2).split('\n');
    const b = JSON.stringify(after, null, 2).split('\n');
    const box = el('div', 'cedar-mcp-diff');
    const cols = [el('pre'), el('pre')];
    for (const [kind, line] of steps(a, b)) {
      if (kind !== 'add') cols[0].append(el('div', kind === 'del' ? 'differs' : '', line || ' '));
      if (kind !== 'del') cols[1].append(el('div', kind === 'add' ? 'differs' : '', line || ' '));
    }
    for (const [pre, label] of [[cols[0], 'mcp.review.before'], [cols[1], 'mcp.review.after']]) {
      const col = el('div');
      col.append(el('small', '', tr(label)), pre);
      box.append(col);
    }
    if ((before?.description || '') === (after?.description || '')) return box;
    const wrap = el('div');
    wrap.append(box, el('small', '', tr('mcp.review.descriptionChanged')), wordDiff(before?.description, after?.description));
    return wrap;
  }

  function lintList(hits) {
    const list = el('ul', 'cedar-mcp-lint');
    for (const h of hits || []) {
      const rule = h.rule || h;
      const li = el('li', 'cedar-set-warn', LINT_RULES.includes(rule) ? tr(`mcp.lint.${rule}`) : rule);
      if (h.excerpt) li.append(el('small', '', ` “${h.excerpt}”`));
      list.append(li);
    }
    return list;
  }

  function toolRow(server, t, reload) {
    const row = el('div', `cedar-set-tool cedar-mcp-tool ${t.status}`);
    const head = el('div', 'cedar-mcp-head');
    head.append(el('code', '', t.name), el('span', '', t.title || t.remote_name));
    head.append(el('span', t.effects === 'write' ? 'cedar-set-warn' : 'cedar-set-note', tr(`mcp.review.effects.${t.effects === 'write' ? 'write' : 'read'}`)));
    head.append(el('span', `cedar-mcp-status ${t.status}`, tr(`mcp.tool.${t.status}`)));
    row.append(head);
    if (t.problem) row.append(note(t.problem, 'cedar-set-error'));
    if (t.lint?.length) row.append(lintList(t.lint));
    if (t.changed && t.approved_definition) {
      row.append(el('strong', '', tr('mcp.review.changed')), diff(t.approved_definition, t.definition));
    }
    const sees = el('details', 'cedar-mcp-sees');
    sees.append(el('summary', '', tr('mcp.review.asModelSees')));
    sees.append(el('pre', '', JSON.stringify(t.as_model_sees, null, 2)));
    row.append(sees);

    const patch = (body) => attempt(() => adminApi('PATCH', `${seg(server.id)}/tools${seg(t.remote_name)}`, body))
      .then(async (r) => { if (r !== undefined) { await reload(); await counts(); } });
    const acts = el('div', 'cedar-set-inline');
    // The sha names the definition shown here: cedar refuses it if the server changed the tool since.
    if (t.status !== 'approved' && t.status !== 'gone') acts.append(button(tr('mcp.review.approve'), () => patch({ status: 'approved', sha: t.sha }), 'primary'));
    if (t.status !== 'blocked') acts.append(button(tr('mcp.review.block'), () => patch({ status: 'blocked' })));
    if (t.status === 'approved' || t.status === 'blocked') acts.append(button(tr('mcp.review.reset'), () => patch({ status: 'pending' })));
    const effects = el('select');
    for (const [value, key] of [['auto', 'mcp.review.effects.auto'], ['read', 'mcp.review.effects.read'], ['write', 'mcp.review.effects.write']]) {
      const o = el('option', '', tr(key));
      o.value = value;
      effects.append(o);
    }
    const shown = t.writes_override === true ? 'write' : t.writes_override === false ? 'read' : 'auto';
    effects.value = shown;
    effects.addEventListener('change', async () => {
      // A tool that changes things, taken as a read, is no longer asked about before it runs.
      if (effects.value === 'read' && t.effects === 'write'
        && !(await cedarConfirm(tr('mcp.review.confirmRead', { tool: t.name }), { ok: tr('mcp.review.effects.read') }))) {
        effects.value = shown;
        return;
      }
      patch({ writes: effects.value === 'auto' ? null : effects.value === 'write' });
    });
    acts.append(effects);
    row.append(acts);

    const override = el('textarea');
    override.rows = 2;
    override.value = t.description_override || '';
    override.placeholder = t.definition?.description || '';
    override.addEventListener('change', async () => {
      const description = override.value.trim() || null;
      // What the model is told the tool does: a new one is asked about, going back to the server's isn't.
      if (description && !(await cedarConfirm(tr('mcp.review.confirmOverride', { tool: t.name }), { ok: tr('mcp.save') }))) {
        override.value = t.description_override || '';
        return;
      }
      patch({ description });
    });
    row.append(field('mcp.review.override', override));
    return row;
  }

  async function reviewSection(server) {
    const box = el('div', 'cedar-mcp-review');
    box.append(el('h3', '', tr('mcp.review.title', { server: server.label })));
    const list = el('div', 'cedar-set-tools');
    box.append(list);
    const reload = async () => {
      const data = await attempt(() => adminApi('GET', `${seg(server.id)}/tools`));
      if (!data) return;
      list.replaceChildren();
      const waiting = data.tools.filter((t) => t.status === 'pending' && !t.problem);
      if (waiting.length) {
        list.append(button(tr('mcp.review.approveAll'), async () => {
          const lines = waiting.map((t) => {
            const hits = (t.lint || []).map((h) => (LINT_RULES.includes(h.rule) ? tr(`mcp.lint.${h.rule}`) : h.rule));
            return hits.length ? `${t.name} ⚠ ${hits.join(', ')}` : t.name;
          });
          const ok = await cedarConfirm(`${tr('mcp.review.approveAllConfirm', { count: waiting.length })}\n\n${lines.join('\n')}`, { ok: tr('mcp.review.approve') });
          if (!ok) return;
          // Exactly the definitions listed above: one changed since is skipped by cedar.
          const tools = waiting.map((t) => ({ name: t.remote_name, sha: t.sha }));
          const done = await attempt(() => adminApi('POST', `${seg(server.id)}/tools/approve`, { tools }));
          if (done === undefined) return;
          if (done?.skipped?.length) deps.toast(tr('mcp.review.skipped', { count: done.skipped.length }));
          await reload();
          await counts();
        }, 'primary'));
      }
      for (const t of data.tools) list.append(toolRow(server, t, reload));
    };
    await reload();
    return box;
  }

  // -- the page ----------------------------------------------------------------------------------

  async function render(editing) {
    const target = section;
    if (!target) return;
    const mine = ++renders;
    // The page's header already says what MCP servers are (`description` below).
    target.replaceChildren();
    if (!adminToken()) {
      renderShared(target);
      return;
    }
    if (!info) return;
    if (!info.enabled) { target.append(note(tr('mcp.status.disabled'))); return; }
    serverList = el('div', 'cedar-set-tools');
    for (const s of info.servers) serverList.append(serverRow(s));
    target.append(serverList);
    target.append(serverForm(editing && editing.id ? editing : null));
    const server = info.servers.find((s) => s.id === reviewing);
    if (!server) return;
    const review = await reviewSection(server);
    // Two renders overlapping (the admin token changing during a load) add one review, not two.
    if (mine === renders) target.append(review);
  }

  // -- read-only, for everyone else ------------------------------------------------------------

  /** The servers and their approved tools, from cedar's tool catalog (`GET /api/tools`). */
  function fromCatalog(catalog) {
    const groups = catalog?.groups || [];
    const group = groups.find((g) => g.id === 'mcp');
    const servers = (group?.servers || []).map((s) => ({
      ...s,
      tools: groups.find((g) => g.id === `mcp:${s.id}`)?.tools || [],
    }));
    return { available: Boolean(group?.available), servers };
  }

  function sharedServer(server) {
    const row = el('div', 'cedar-set-tool cedar-mcp-server');
    const head = el('div', 'cedar-mcp-head');
    head.append(el('strong', '', server.label), el('code', '', server.id), statusPill({ ...server, enabled: server.status !== 'disabled' }));
    row.append(head);
    if (!server.tools.length) {
      row.append(note(tr('mcp.shared.noTools')));
      return row;
    }
    const list = el('div', 'cedar-mcp-shared-tools');
    for (const t of server.tools) {
      const item = el('div', 'cedar-mcp-shared-tool');
      const top = el('div', 'cedar-mcp-head');
      top.append(el('code', '', t.name));
      top.append(el('span', t.writes ? 'cedar-set-warn' : 'cedar-set-note', tr(`mcp.review.effects.${t.writes ? 'write' : 'read'}`)));
      item.append(top);
      // cedar starts the description with "[<label>, third-party MCP server]" for the model.
      const text = (t.description || '').replace(/^\[[^\]]*\]\s*/, '');
      if (text) item.append(note(text, 'cedar-set-note cedar-mcp-shared-desc'));
      list.append(item);
    }
    row.append(list);
    return row;
  }

  function renderShared(target) {
    if (!shared) {
      target.append(note(tr('settings.loading')));
    } else if (!shared.servers.length) {
      target.append(note(tr('mcp.shared.none')));
    } else {
      target.append(note(tr('mcp.shared.intro')));
      const list = el('div', 'cedar-set-tools');
      for (const s of shared.servers) list.append(sharedServer(s));
      target.append(list);
    }
    const admin = el('div', 'cedar-set-inline cedar-mcp-shared-admin');
    admin.append(note(tr('mcp.shared.admin')), button(tr('slack.openServer'), () => shell()?.go('server')));
    target.append(admin);
  }

  async function loadShared() {
    try {
      shared = fromCatalog(await deps.api('GET', '/tools'));
    } catch (e) {
      shared = null;
      section?.replaceChildren(note(e.message, 'cedar-set-error'));
      return;
    }
    await render();
    shell()?.refresh('mcp');
  }

  /** After a review: the servers' counts and the page's line in the nav, without redrawing the page. */
  async function counts() {
    const fresh = await attempt(() => adminApi('GET', ''));
    if (!fresh) return;
    info = fresh;
    serverList?.replaceChildren(...info.servers.map(serverRow));
    shell()?.refresh('mcp');
    toolsChanged();
  }

  /** Tell the tool pickers (Settings → Tools, the composer's Tools button) to load cedar's list again. */
  const toolsChanged = () => document.dispatchEvent(new CustomEvent('cedar-tools-changed'));

  async function changed() {
    await load();
    toolsChanged();
  }

  async function load() {
    if (!adminToken()) { info = null; await render(); await loadShared(); return; }
    shared = null;
    try {
      info = await adminApi('GET', '');
    } catch (e) {
      info = null;
      section?.replaceChildren(note(e.message, 'cedar-set-error'));
      return;
    }
    await render();
    shell()?.refresh('mcp');
  }

  async function renderPage(target) {
    section = target;
    await load();
  }

  function summary() {
    if (!adminToken()) {
      if (!shared) return null;
      return shared.servers.length
        ? { text: tr('mcp.summary.servers', { count: shared.servers.length }), kind: 'ok' }
        : tr('mcp.summary.none');
    }
    if (!info?.servers?.length) return null;
    const waiting = info.servers.reduce((n, s) => n + (s.counts?.pending || 0), 0);
    return waiting
      ? tr('mcp.summary.waiting', { count: waiting })
      : { text: tr('mcp.summary.servers', { count: info.servers.length }), kind: 'ok' };
  }

  function bind() {
    const s = shell();
    if (!s) return;
    const body = document.getElementById('settings-body');
    if (body && !body.querySelector('.settings-page[data-page="mcp"]')) {
      const page = el('section', 'settings-page');
      page.dataset.page = 'mcp';
      page.id = 'mcp-section';
      page.hidden = true;
      page.setAttribute('aria-live', 'polite');
      const server = body.querySelector('.settings-page[data-page="server"]');
      body.insertBefore(page, server);
    }
    s.register({
      id: 'mcp', label: tr('shell.page.mcp'), title: tr('shell.page.mcp'),
      description: tr('mcp.intro'),
      render: renderPage, summary, footer: false,
    });
    // Unlocking (or locking) Settings → Server while the dialog is open.
    document.addEventListener('cedar-admin-changed', () => { if (section) load(); });
  }

  function init(helpers) {
    deps = helpers;
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', bind);
    else bind();
  }

  return { init };
})();
