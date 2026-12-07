'use strict';

// The Pictures page of Settings (framed by settings-shell.js, id `pictures`): where the agent's
// pictures are made. Nowhere (the default), on the computer Cedar runs on, or by a provider of
// image models that the person names, with its key. GET /api/images says which; PUT /api/images
// chooses, DELETE /api/images/local removes what was downloaded for this computer. Changing it
// is for whoever manages the models (the admin token, where the server asks for one).
//
// The providers offered are the `image_providers` of /model-servers.json: ones known to serve
// open image models over OpenAI's images API. Any other address that speaks it can be typed.
//
// The chat page hands over its helpers through cedarPictures.init({ toast, authHeaders }).

const cedarPictures = (() => {
  const ADMIN_KEY = 'cedar-chat-admin';
  /** How often the page asks how far the download is. */
  const POLL_MS = 1000;
  const OTHER = '';

  let deps = null;
  let status = null;      // GET /api/images, as last loaded
  let providers = [];     // /model-servers.json's image_providers
  let section = null;
  let poll = null;
  /** What is typed in the provider form, kept over a redraw. */
  let form = null;

  const tr = (key, vars) => cedarI18n.t(key, vars);

  function el(tag, className, text) {
    const e = document.createElement(tag);
    if (className) e.className = className;
    if (text !== undefined) e.textContent = text;
    return e;
  }

  function megabytes(bytes) {
    return cedarI18n.number(Math.round(bytes / 1e6), { useGrouping: false });
  }

  function shell() {
    return typeof cedarSettingsShell === 'undefined' ? null : cedarSettingsShell;
  }

  function adminToken() {
    try { return sessionStorage.getItem(ADMIN_KEY) || ''; } catch { return ''; }
  }

  async function call(method, path, body) {
    const headers = { ...(deps.authHeaders ? deps.authHeaders() : {}) };
    if (method !== 'GET' && adminToken()) headers['X-Admin-Token'] = adminToken();
    if (body !== undefined) headers['Content-Type'] = 'application/json';
    const res = await fetch(`/api/images${path}`, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
    const data = await res.json().catch(() => null);
    if (!res.ok) throw new Error(data?.error?.message || tr('pictures.requestFailed', { status: String(res.status) }));
    return data;
  }

  async function refresh() {
    try { status = await call('GET', ''); } catch { status = null; }
    return status;
  }

  function act(labelText, run, className = 'copy-btn') {
    const b = el('button', className, labelText);
    b.type = 'button';
    b.addEventListener('click', async () => {
      b.disabled = true;
      try {
        const next = await run();
        if (next) { status = next; form = null; }
      } catch (e) {
        deps.toast(e.message);
      }
      draw();
    });
    return b;
  }

  const choose = (mode, more) => call('PUT', '', { mode, ...more });

  async function removeDownload() {
    if (!(await cedarConfirm(tr('pictures.removeConfirm'), { ok: tr('pictures.remove') }))) return null;
    return call('DELETE', '/local');
  }

  function badge(text, kind) {
    return el('span', `cedar-set-badge ${kind || ''}`.trim(), text);
  }

  function notes(lines) {
    const list = el('ul', 'cedar-voice-notes');
    for (const line of lines) list.append(el('li', '', line));
    return list;
  }

  // -- on this computer --------------------------------------------------------------------------

  function progress(local) {
    const wrap = el('div', 'cedar-voice-progress');
    const bar = el('progress');
    bar.max = local.total || 1;
    bar.value = Math.min(local.got || 0, local.total || 1);
    const text = local.step === 'checking' ? tr('pictures.step.checking')
      : local.step === 'unpacking' ? tr('pictures.step.unpacking')
      : tr('pictures.step.downloading', { got: megabytes(local.got || 0), total: megabytes(local.total || 0) });
    wrap.append(bar, el('small', '', text));
    return wrap;
  }

  function localCard(s) {
    const local = s.local || { state: 'unsupported' };
    const chosen = s.mode === 'local';
    const row = el('div', 'cedar-set-integration');
    const main = el('div', 'cedar-set-integration-main');
    const side = el('div', 'cedar-set-integration-side');
    main.append(el('strong', '', tr('pictures.local.title')));
    const parts = [row];
    row.append(main, side);
    if (local.state === 'unsupported') {
      main.append(el('small', '', local.reason || tr('pictures.local.unsupported')));
      side.append(badge(tr('pictures.state.unavailable')));
      return parts;
    }
    main.append(el('small', '', local.custom ? tr('pictures.local.custom')
      : tr('pictures.local.what', { model: local.model?.label || '', author: local.model?.author || '' })));
    if (local.state === 'installing') {
      main.append(progress(local));
      side.append(badge(tr('pictures.state.installing'), 'warn'), act(tr('pictures.stopDownload'), () => choose('off')));
      poll = setTimeout(async () => { await refresh(); draw(); }, POLL_MS);
    } else if (local.state === 'failed') {
      side.append(badge(tr('pictures.state.failed'), 'warn'), act(tr('pictures.retry'), () => choose('local'), 'copy-btn primary'), act(tr('pictures.turnOff'), () => choose('off')));
      parts.push(el('p', 'cedar-set-error', tr('pictures.installFailed', { error: local.error || '' })));
    } else if (chosen) {
      side.append(badge(tr('pictures.state.on'), 'ok'), act(tr('pictures.turnOff'), () => choose('off')));
    } else {
      const first = !local.installed && !local.custom;
      side.append(act(first ? tr('pictures.useLocalDownload', { size: megabytes(local.download_bytes || 0) }) : tr('pictures.useLocal'), () => choose('local'), 'copy-btn primary'));
    }
    if (local.installed && !local.custom && local.state !== 'installing') side.append(act(tr('pictures.remove'), removeDownload));
    if (!local.custom) {
      const lines = [tr('pictures.local.note.private'), tr('pictures.local.note.speed', { size: megabytes(local.download_bytes || 0) })];
      if (local.model?.license) lines.push(tr('pictures.local.note.license', { model: local.model.label, author: local.model.author, license: local.model.license, runtime: local.runtime || '' }));
      parts.push(notes(lines));
    }
    return parts;
  }

  // -- a provider --------------------------------------------------------------------------------

  function hostOf(address) {
    try { return new URL(address).hostname; } catch { return ''; }
  }

  function field(labelText, input) {
    const f = el('label', 'cedar-set-field');
    f.append(el('span', 'cedar-set-field-head', labelText), input);
    return f;
  }

  function input(value, placeholder, type = 'text') {
    const i = el('input');
    i.type = type;
    i.value = value || '';
    i.placeholder = placeholder || '';
    i.autocomplete = 'off';
    i.spellcheck = false;
    return i;
  }

  function remoteCard(s) {
    const saved = s.remote;
    const chosen = s.mode === 'remote';
    // Nothing saved yet: the first provider of the list, with the model it suggests.
    form ??= saved ? { base_url: saved.base_url, model: saved.model, api_key: '' }
      : { base_url: providers[0]?.base_url || '', model: providers[0]?.model || '', api_key: '' };
    const row = el('div', 'cedar-set-integration');
    const main = el('div', 'cedar-set-integration-main');
    const side = el('div', 'cedar-set-integration-side');
    main.append(el('strong', '', tr('pictures.remote.title')));
    main.append(el('small', '', chosen ? tr('pictures.remote.using', { model: saved.model, host: saved.host }) : tr('pictures.remote.what')));
    if (chosen) side.append(badge(tr('pictures.state.on'), 'ok'), act(tr('pictures.turnOff'), () => choose('off')));
    row.append(main, side);

    const known = providers.find((p) => p.base_url === form.base_url);
    const pick = el('select');
    for (const p of providers) pick.append(new Option(p.name, p.base_url));
    pick.append(new Option(tr('pictures.remote.other'), OTHER));
    pick.value = known ? known.base_url : OTHER;
    const address = input(form.base_url, 'https://…/v1', 'url');
    const model = input(form.model, known?.model || '');
    const key = input(form.api_key, saved?.key_saved && saved.base_url === form.base_url ? tr('pictures.remote.keySaved') : '', 'password');
    pick.addEventListener('change', () => {
      const p = providers.find((x) => x.base_url === pick.value);
      form.base_url = p ? p.base_url : '';
      form.model = p?.model || '';
      draw();
    });
    address.addEventListener('input', () => { form.base_url = address.value.trim(); });
    model.addEventListener('input', () => { form.model = model.value.trim(); });
    key.addEventListener('input', () => { form.api_key = key.value.trim(); });

    const fields = el('div', 'cedar-set-fields');
    fields.append(field(tr('pictures.remote.provider'), pick), field(tr('pictures.remote.model'), model), field(tr('pictures.remote.key'), key));
    const parts = [row, fields];
    if (!known) parts.push(field(tr('pictures.remote.address'), address));

    const save = act(chosen ? tr('pictures.remote.save') : tr('pictures.remote.use'), () => {
      if (!form.base_url || !form.model) throw new Error(tr('pictures.remote.incomplete'));
      const body = { base_url: form.base_url, model: form.model };
      if (form.api_key) body.api_key = form.api_key;
      return choose('remote', body);
    }, 'copy-btn primary');
    const bar = el('div', 'cedar-set-inline');
    bar.append(save);
    if (known?.docs) {
      const link = el('a', '', tr('pictures.remote.docs', { name: known.name }));
      link.href = known.docs;
      link.target = '_blank';
      link.rel = 'noopener noreferrer';
      bar.append(link);
    }
    parts.push(bar);

    const host = hostOf(form.base_url) || tr('pictures.remote.theProvider');
    const lines = [tr('pictures.remote.note.sent', { host }), tr('pictures.remote.note.private'), tr('pictures.remote.note.key')];
    if (s.storage === false) lines.push(tr('pictures.remote.note.noStorage'));
    parts.push(notes(lines));
    return parts;
  }

  function draw() {
    if (!section) return;
    clearTimeout(poll);
    poll = null;
    const s = status;
    if (!s) {
      section.replaceChildren(el('p', 'cedar-set-error', tr('pictures.loadFailed')));
      return;
    }
    const parts = [];
    if (s.tool === false) parts.push(el('p', 'cedar-set-note', tr('pictures.toolOff')));
    else parts.push(...localCard(s), ...remoteCard(s));
    section.replaceChildren(...parts);
    shell()?.refresh('pictures');
  }

  async function renderPage(sectionEl) {
    section = sectionEl;
    form = null;
    section.replaceChildren(el('p', 'cedar-set-note', tr('pictures.checking')));
    const servers = fetch('/model-servers.json').then((r) => r.json()).catch(() => ({}));
    await refresh();
    providers = (await servers).image_providers || [];
    draw();
  }

  function summary() {
    if (!status) return null;
    if (status.tool === false) return { text: tr('pictures.state.off'), kind: '' };
    if (status.mode === 'remote') return status.remote?.host || tr('pictures.state.on');
    if (status.mode === 'local') {
      const state = status.local?.state;
      if (state === 'installing') return { text: tr('pictures.state.installing'), kind: '' };
      if (state === 'failed') return { text: tr('pictures.state.failed'), kind: 'warn' };
      return tr('pictures.summary.local');
    }
    return { text: tr('pictures.state.off'), kind: '' };
  }

  function bind() {
    const body = document.getElementById('settings-body');
    if (!shell() || !body) return;
    if (!body.querySelector('.settings-page[data-page="pictures"]')) {
      const page = el('section', 'settings-page');
      page.dataset.page = 'pictures';
      page.id = 'pictures-section';
      page.hidden = true;
      page.setAttribute('aria-live', 'polite');
      body.append(page);
    }
    shell().register({
      id: 'pictures', label: tr('pictures.label'), title: tr('pictures.title'),
      description: tr('pictures.description'),
      render: renderPage, summary, footer: false,
    });
    refresh().then(() => shell()?.refresh('pictures'));
  }

  function init(helpers) {
    deps = helpers;
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', bind);
    else bind();
  }

  return { init, refresh };
})();
