'use strict';

// Settings → External requests: what was sent to outside APIs for this user (`GET /api/egress`),
// newest first, in a table: the tool that sent it (if one did), the API, the request, the
// response, when, and an action that switches that tool off for this user's conversations and
// agents, or back on (`PUT /api/tools/{name}/off`). Cedar's own records (its tools, the model
// and media providers) and this chat server's (push services, Pushover, mail, Slack, the update
// check) come as one list. What is shown is cut down for reading on the server: no headers,
// credentials replaced, the start of each body. Requests to this computer are not listed.
// Clear log forgets them; nothing here needs saving.

const cedarEgress = (() => {
  const PAGE = 50;

  let api = null;
  let toast = () => {};
  /** The rows loaded so far, newest first, and where the next page starts (null: no more). */
  let calls = [];
  let nextBefore = null;
  let meta = null;        // { supported, recording, keep_days } of the last answer
  let loading = false;
  let error = '';
  const open = new Set(); // ids whose request and response are shown in full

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

  /** The day and, under it, the time to the second: a narrow column says both. */
  function when(iso) {
    const cell = el('td', 'cedar-egress-when');
    if (!iso) return cell;
    const at = new Date(iso);
    const sameYear = at.getFullYear() === new Date().getFullYear();
    const day = at.toLocaleDateString(cedarI18n.locale, sameYear ? { day: 'numeric', month: 'short' } : { day: 'numeric', month: 'short', year: 'numeric' });
    const time = at.toLocaleTimeString(cedarI18n.locale, { hour: '2-digit', minute: '2-digit', second: '2-digit' });
    cell.append(el('div', '', day), el('div', '', time));
    cell.title = at.toLocaleString(cedarI18n.locale);
    return cell;
  }

  const section = () => document.querySelector('.settings-page[data-page="egress"]');

  // Drawn whether or not it is the page in front: the shell draws every page once as Settings
  // opens and only shows them after.
  function redraw() {
    const s = section();
    if (s) render(s);
  }

  async function load(more) {
    if (!api || loading) return;
    loading = true;
    error = '';
    redraw();
    try {
      const before = more && nextBefore ? `&before=${nextBefore}` : '';
      const body = await api('GET', `/egress?limit=${PAGE}${before}`);
      calls = more ? calls.concat(body.calls || []) : (body.calls || []);
      nextBefore = body.next_before ?? null;
      meta = { supported: body.supported !== false, recording: body.recording !== false, keep_days: body.keep_days || 30 };
    } catch (e) {
      error = e.message;
    } finally {
      loading = false;
      redraw();
      if (typeof cedarSettingsShell !== 'undefined') cedarSettingsShell.refresh('egress');
    }
  }

  async function setOff(tool, off) {
    try {
      await api('PUT', `/tools/${encodeURIComponent(tool)}/off`, { off });
      for (const c of calls) if (c.tool === tool) c.tool_off = off;
      toast(tr(off ? 'egress.turnedOff' : 'egress.turnedOn', { tool }));
      // The Tools page shows the same switch.
      document.dispatchEvent(new CustomEvent('cedar-tools-off-changed', { detail: { tool, off } }));
    } catch (e) {
      toast(tr('egress.switchFailed', { tool, error: e.message }));
    }
    redraw();
  }

  async function clear() {
    if (!(await cedarConfirm(tr('egress.clearConfirm'), { ok: tr('egress.clear') }))) return;
    try {
      await api('DELETE', '/egress');
      calls = [];
      nextBefore = null;
      open.clear();
    } catch (e) {
      toast(tr('egress.clearFailed', { error: e.message }));
    }
    redraw();
    if (typeof cedarSettingsShell !== 'undefined') cedarSettingsShell.refresh('egress');
  }

  /** What came back, in a few words: the status, or why nothing came. */
  function outcome(call) {
    if (call.error) return { text: tr('egress.failed'), kind: 'warn', title: call.error };
    if (call.status === null || call.status === undefined) return { text: tr('egress.sent'), kind: '', title: '' };
    return { text: String(call.status), kind: call.status >= 200 && call.status < 400 ? 'ok' : 'warn', title: '' };
  }

  function details(call) {
    const row = el('tr', 'cedar-egress-details');
    const td = el('td');
    td.colSpan = 6;
    const part = (label, text) => {
      const wrap = el('div', 'cedar-egress-part');
      wrap.append(el('div', 'cedar-egress-part-label', label));
      const pre = el('pre', 'cedar-egress-body', text || tr('egress.nothing'));
      wrap.append(pre);
      return wrap;
    };
    td.append(
      part(tr('egress.col.request'), `${call.method} ${call.url}${call.request ? `\n\n${call.request}` : ''}`),
      part(tr('egress.col.response'), call.error ? `${call.error}${call.response ? `\n\n${call.response}` : ''}` : call.response),
    );
    row.append(td);
    return row;
  }

  const COLUMNS = ['tool', 'api', 'request', 'response', 'when', 'actions'];

  function row(call) {
    const r = el('tr', 'cedar-egress-row');
    const tool = el('td', 'cedar-egress-tool');
    if (call.tool) tool.append(el('code', '', call.tool));
    else tool.append(el('span', 'cedar-egress-none', '—'));
    tool.title = call.tool || tr('egress.noTool');

    const apiCell = el('td', 'cedar-egress-api');
    apiCell.append(el('div', '', call.api), el('div', 'cedar-egress-host', call.host));

    const request = el('td', 'cedar-egress-request');
    const line = el('div', 'cedar-egress-line');
    line.append(el('span', 'cedar-egress-method', call.method), document.createTextNode(` ${call.url}`));
    line.title = `${call.method} ${call.url}`;
    request.append(line);
    if (call.request) {
      const sent = el('div', 'cedar-egress-preview', call.request);
      sent.title = call.request.slice(0, 600);
      request.append(sent);
    }

    const response = el('td', 'cedar-egress-response');
    const what = outcome(call);
    const badge = el('span', `cedar-set-badge${what.kind ? ` ${what.kind}` : ''}`, what.text);
    if (what.title) badge.title = what.title;
    response.append(badge);
    const got = call.error || call.response;
    if (got) {
      const preview = el('div', 'cedar-egress-preview', got);
      preview.title = got.slice(0, 600);
      response.append(preview);
    }

    const time = when(call.started_at);

    const actionCell = el('td', 'cedar-egress-actcell');
    const actions = el('div', 'cedar-egress-actions');
    actionCell.append(actions);
    const shown = open.has(call.id);
    const toggle = button(tr(shown ? 'egress.hide' : 'egress.show'), () => {
      if (shown) open.delete(call.id); else open.add(call.id);
      redraw();
    });
    toggle.setAttribute('aria-expanded', String(shown));
    actions.append(toggle);
    if (call.tool) {
      const off = call.tool_off === true;
      const sw = button(tr(off ? 'egress.turnOn' : 'egress.turnOff'), () => setOff(call.tool, !off), off ? 'copy-btn' : 'copy-btn danger');
      sw.title = tr(off ? 'egress.turnOn.hint' : 'egress.turnOff.hint', { tool: call.tool });
      actions.append(sw);
      if (off) actions.append(el('span', 'cedar-set-badge warn', tr('egress.off')));
    }

    // On a narrow screen a row is a card, and each cell says which column it is.
    const cells = [tool, apiCell, request, response, time, actionCell];
    COLUMNS.forEach((key, i) => { cells[i].dataset.label = tr(`egress.col.${key}`); });
    r.append(...cells);
    return r;
  }

  function table() {
    const wrap = el('div', 'cedar-egress-rows');
    const t = el('table', 'cedar-egress-table');
    const head = el('tr');
    for (const key of COLUMNS) head.append(el('th', '', tr(`egress.col.${key}`)));
    const thead = el('thead');
    thead.append(head);
    const tbody = el('tbody');
    for (const call of calls) {
      tbody.append(row(call));
      if (open.has(call.id)) tbody.append(details(call));
    }
    t.append(thead, tbody);
    wrap.append(t);
    return wrap;
  }

  function render(s) {
    s.replaceChildren();
    const days = meta?.keep_days || 30;
    s.append(el('p', 'cedar-set-note', tr('egress.what', { count: days })));
    s.append(el('p', 'cedar-set-note', tr('egress.notListed')));
    if (meta && !meta.recording) s.append(el('p', 'cedar-set-note cedar-egress-warn', tr('egress.notRecording')));
    else if (meta && !meta.supported) s.append(el('p', 'cedar-set-note cedar-egress-warn', tr('egress.oldServer')));
    if (error) s.append(el('p', 'cedar-set-note cedar-egress-warn', tr('egress.loadFailed', { error })));

    const bar = el('div', 'cedar-egress-bar');
    bar.append(button(tr('egress.refresh'), () => load(false)));
    if (calls.length) bar.append(button(tr('egress.clear'), clear, 'copy-btn danger'));
    if (loading) bar.append(el('span', 'cedar-egress-host', tr('egress.loading')));
    s.append(bar);

    if (!calls.length) {
      if (!loading && !error) s.append(el('p', 'cedar-set-note cedar-egress-empty', tr('egress.empty')));
      return;
    }
    s.append(table());
    if (nextBefore !== null) s.append(button(tr('egress.more'), () => load(true)));
  }

  function summary() {
    if (!meta) return null;
    if (!calls.length) return tr('egress.summary.none');
    return nextBefore !== null ? tr('egress.summary.more', { count: calls.length }) : tr('egress.summary.count', { count: calls.length });
  }

  function bindSettings() {
    if (typeof cedarSettingsShell === 'undefined') return;
    const body = document.getElementById('settings-body');
    if (!body) return;
    if (!body.querySelector('.settings-page[data-page="egress"]')) {
      const s = el('section', 'settings-page');
      s.dataset.page = 'egress';
      s.id = 'egress-section';
      s.hidden = true;
      body.append(s);
    }
    cedarSettingsShell.register({
      id: 'egress',
      label: tr('egress.title'),
      title: tr('egress.title'),
      description: tr('egress.description'),
      // What is shown at once, then again as the server has it now.
      render(s) {
        render(s);
        if (!loading) load(false);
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
