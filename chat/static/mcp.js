'use strict';

// The MCP servers page of Settings (framed by settings-shell.js, id `mcp`): the MCP servers an
// admin connects to Cedar, and the review of their tools. Above them stand Google and the Slack app
// for people's own accounts, which Cedar connects to itself (settings.js, renderConnections). Everything here goes through
// /api/integrations/mcp*, with the admin token, asked for here or under Settings -> Server; cedar-chat passes the
// calls to cedar's /v1/admin/mcp. A tool reaches the model only once approved here, and comes back
// here when its definition changes. A server that asks for OAuth is signed in to from here: the
// browser goes to its authorization server and comes back to /?mcp=… (the desktop app sends it
// to the default browser instead, see signIn).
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
//   config() -> {admin_enabled, …}             the server's /api/config

const cedarMcp = (() => {
  const LINT_RULES = ['hidden_instructions', 'override_phrases', 'urls', 'other_tools', 'invisible_chars', 'long_description'];
  // Well-known servers the form can be filled in for. `scheme`: how the key is sent when it is
  // pasted alone (Basic takes "email:token"). Only servers that take a key are here: signing in with
  // OAuth needs a client registered for this Cedar first. Google and Slack aren't: Cedar has its own
  // connection to both, at the top of this page.
  const PRESETS = [
    { id: 'github', name: 'GitHub', url: 'https://api.githubcopilot.com/mcp/', header: 'Authorization', scheme: 'Bearer', key: 'github_pat_…', keys: 'https://github.com/settings/personal-access-tokens' },
    { id: 'linear', name: 'Linear', url: 'https://mcp.linear.app/mcp', header: 'Authorization', scheme: 'Bearer', key: 'lin_api_…', keys: 'https://linear.app/settings/account/security' },
    { id: 'atlassian', name: 'Jira & Confluence', url: 'https://mcp.atlassian.com/v1/mcp', header: 'Authorization', scheme: 'Basic', key: 'you@example.com:…', keys: 'https://id.atlassian.com/manage-profile/security/api-tokens' },
    { id: 'stripe', name: 'Stripe', url: 'https://mcp.stripe.com', header: 'Authorization', scheme: 'Bearer', key: 'rk_…', keys: 'https://dashboard.stripe.com/apikeys' },
    { id: 'huggingface', name: 'Hugging Face', url: 'https://huggingface.co/mcp', header: 'Authorization', scheme: 'Bearer', key: 'hf_…', keys: 'https://huggingface.co/settings/tokens' },
    { id: 'context7', name: 'Context7', url: 'https://mcp.context7.com/mcp', header: 'CONTEXT7_API_KEY', key: 'ctx7sk…', keys: 'https://context7.com/dashboard' },
  ];
  let deps = null;
  let info = null;  // /api/integrations/mcp, as last loaded
  let shared = null;  // without the admin token: { available, servers: [{ id, label, status, tools }] }
  let section = null;
  let unlockCard = null;  // without the admin token: how to get past that; kept across renders with what is typed there
  let unlockError = '';  // why the admin token last typed was turned away
  let connections = null;  // Google and Slack, drawn by settings.js; kept across renders with what is typed there
  let reviewing = null;  // the id of the server whose tools are shown
  let formFor = null;  // the form that is open: null, 'new', or the id of the server being changed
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
  /** A way back cedar won't sign in with: plain http, and not on this computer. MCP authorization
   * wants https or a localhost address, and cedar refuses the others. */
  const plainHttpElsewhere = (uri) => {
    try {
      const u = new URL(uri);
      const here = u.hostname === 'localhost' || u.hostname === '[::1]' || /^127\.\d+\.\d+\.\d+$/.test(u.hostname);
      return u.protocol === 'http:' && !here;
    } catch {
      return false;
    }
  };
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
    if (!res.ok) {
      const err = new Error(data?.error?.message || tr('settings.requestFailed', { status: res.status }));
      err.status = res.status;
      throw err;
    }
    return data;
  }

  const seg = (s) => `/${encodeURIComponent(s)}`;

  async function attempt(work) {
    try { return await work(); } catch (e) { deps.toast(e.message); return undefined; }
  }

  // -- the list ----------------------------------------------------------------------------------

  function statusPill(server) {
    const key = server.enabled ? `mcp.status.${server.status || 'unchecked'}` : 'mcp.status.disabled';
    const pill = el('span', `cedar-mcp-status ${server.enabled ? server.status || '' : 'disabled'}`, tr(key));
    if (server.last_error) pill.title = server.last_error;
    return pill;
  }

  /** Draw the page with the form open, and put the cursor in its first field. */
  async function openForm() {
    await render();
    const form = section?.querySelector('.cedar-mcp-form');
    // A server's form stands where its card was, which may be far down the list.
    if (formFor !== 'new') form?.scrollIntoView({ block: 'start' });
    form?.querySelector('input:not(:disabled)')?.focus();
  }

  /** The servers' heading, with the button that opens the form to add one. */
  function serversHead(empty) {
    const head = el('div', 'cedar-set-block-head');
    head.append(el('h3', 'cedar-mcp-title', tr('mcp.servers')));
    if (formFor !== 'new') {
      const add = button(`+ ${tr('mcp.add')}`, () => { formFor = 'new'; openForm(); }, empty ? 'primary cedar-mcp-btn' : 'settings-ghost');
      head.append(add);
    }
    return head;
  }

  /** Send the browser to the authorization server of `server`; it comes back to /?mcp=… (see
   * reportRedirect), once cedar holds the tokens. */
  async function signIn(server) {
    // The app's web view has none of the browser's sessions and can't do every way of signing
    // in (passkeys, a password manager): cedar-chat says when the app can open the page in the
    // default browser (desktop/src/window.rs), and this page checks again when the window comes
    // forward.
    const app = window.__CEDAR_DESKTOP_APP__ === true;
    const answer = await attempt(() => adminApi('POST', `${seg(server.id)}/connect${app ? '?browser=1' : ''}`));
    if (!answer?.url) return;
    if (!answer.browser) { location.assign(answer.url); return; }
    cedarAskApp(`/__cedar-app/open?url=${encodeURIComponent(answer.url)}`);
    deps.toast(tr('mcp.oauth.continueInBrowser', { server: server.label || server.id }));
    awaitBrowserSignIn(server.id, new URL(answer.url).searchParams.get('state'));
  }

  /** After a "Sign in" the app sent to the browser: when the app's window comes forward again,
   * show the servers anew and ask cedar-chat how the sign-in `state` names ended (the browser came
   * back to it, which this page can't see when Cedar was signed in already); once it has, do what
   * the redirect does in the window (reportRedirect). Ten minutes at most. */
  let browserSignIn = null;
  function awaitBrowserSignIn(id, state) {
    browserSignIn?.();
    const until = Date.now() + 10 * 60 * 1000;
    const check = async () => {
      if (document.visibilityState === 'hidden') return;
      if (Date.now() > until) return stop();
      const ended = state ? await adminApi('GET', `${seg(id)}/connect?state=${encodeURIComponent(state)}`).catch(() => null) : null;
      const fresh = await adminApi('GET', '').catch(() => null);
      if (fresh) showCards(fresh);
      if (!ended?.done) return;  // asked again next time
      stop();
      if (!ended.ok) { deps.toast(tr('mcp.oauth.failed', { error: ended.message || '' })); return; }
      deps.toast(tr('mcp.oauth.connected'));
      toolsChanged();
      // As after a sign-in in the window (reportRedirect): Settings shows the server's tools,
      // below a form still being filled in.
      reviewing = id;
      if (shell()?.isOpen()) { shell().go('mcp'); await showReview(); } else shell()?.open('mcp');
    };
    const stop = () => {
      window.removeEventListener('focus', check);
      document.removeEventListener('visibilitychange', check);
      browserSignIn = null;
    };
    window.addEventListener('focus', check);
    document.addEventListener('visibilitychange', check);
    browserSignIn = stop;
  }

  /** A server as a card: its name, status and address, what its tools are at, and what to do. */
  function serverRow(server) {
    const row = el('div', 'cedar-set-integration cedar-mcp-server');
    row.dataset.id = server.id;
    if (!server.enabled) row.classList.add('off');
    const main = el('div', 'cedar-set-integration-main');
    const name = el('div', 'cedar-mcp-name');
    name.append(el('strong', '', server.label || server.id), statusPill(server));
    if (server.oauth) {
      const signedIn = !!server.oauth.signed_in;
      name.append(el('span', `cedar-mcp-status ${signedIn ? 'ready' : 'pending'}`, tr(signedIn ? 'mcp.oauth.signedIn' : 'mcp.oauth.signedOut')));
    }
    if (server.source === 'file') name.append(el('span', 'cedar-set-badge', tr('mcp.source.file')));
    main.append(name);
    const where = el('small', 'cedar-mcp-where');
    where.append(el('code', '', server.url || server.id));
    if (server.era) where.append(el('span', '', `· ${server.era}`));
    main.append(where);
    // cedar counts a changed tool among the pending ones too: each tool is told once here.
    const raw = server.counts || {};
    const c = { ...raw, pending: (raw.pending || 0) - (raw.changed || 0) };
    const waiting = (c.pending || 0) + (c.changed || 0);
    const counts = ['approved', 'pending', 'changed', 'blocked']
      .filter((k) => k === 'approved' || c[k] > 0)
      .map((k) => tr(`mcp.count.${k}`, { count: c[k] || 0 }));
    main.append(el('small', `cedar-mcp-counts${waiting ? ' waiting' : ''}`, counts.join(' · ')));

    const side = el('div', 'cedar-set-integration-side');
    if (server.oauth) {
      // "Sign in again" once Cedar has been signed in, whether it still is or the sign-in has
      // ended: a server that asks to sign in lists its tools only to a signed-in Cedar.
      const signedIn = !!server.oauth.signed_in;
      const again = signedIn || (raw.approved || 0) + (raw.pending || 0) + (raw.blocked || 0) > 0;
      side.append(button(tr(again ? 'mcp.oauth.signInAgain' : 'mcp.oauth.signIn'), () => signIn(server), signedIn ? 'copy-btn' : 'copy-btn primary'));
    }
    const open = reviewing === server.id;
    const review = button(tr('mcp.review.open'), () => { reviewing = open ? null : server.id; render(); }, waiting && !open ? 'copy-btn primary' : 'copy-btn');
    review.setAttribute('aria-expanded', String(open));
    side.append(review);
    if (server.source !== 'file') side.append(button(tr('mcp.edit'), () => { formFor = server.id; openForm(); }));
    side.append(button(tr('mcp.refresh'), async () => {
      if (await attempt(() => adminApi('POST', `${seg(server.id)}/refresh`)) !== undefined) await changed();
    }));
    if (server.source !== 'file') {
      side.append(button(tr('mcp.delete'), async () => {
        if (!(await cedarConfirm(tr('mcp.deleteConfirm', { server: server.label }), { ok: tr('mcp.delete') }))) return;
        if (await attempt(() => adminApi('DELETE', seg(server.id))) !== undefined) { reviewing = null; await changed(); }
      }));
    }
    row.append(main, side);
    return row;
  }

  // -- the form ----------------------------------------------------------------------------------

  function field(labelKey, input, hintKey) {
    const l = el('label', 'cedar-set-field');
    l.append(el('span', 'cedar-set-field-head', tr(labelKey)), input);
    if (hintKey) l.append(el('small', 'cedar-set-field-note', tr(hintKey)));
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

  /** A pasted key as the preset's header sends it; one that already names its scheme stays. */
  function withScheme(value, scheme) {
    const v = value.trim();
    if (!scheme) return value;
    if (/\s/.test(v)) return v;
    if (scheme === 'Basic' && v.includes(':')) return `Basic ${btoa(String.fromCharCode(...new TextEncoder().encode(v)))}`;
    return `${scheme} ${v}`;
  }

  /** The presets over an empty form. `fill(preset)` puts one in the form. */
  function presetPicker(url, fill) {
    const box = el('div', 'cedar-set-presets');
    box.append(el('span', '', tr('settings.add.presets')));
    const hint = el('small', 'cedar-set-field-note');
    hint.setAttribute('role', 'status');
    // The preset whose address is in the field is marked, with the key that server needs.
    const mark = () => {
      hint.replaceChildren();
      hint.hidden = true;
      for (const b of box.querySelectorAll('button[data-preset]')) {
        const preset = PRESETS[Number(b.dataset.preset)];
        const chosen = preset.url === url.value.trim();
        b.classList.toggle('chosen', chosen);
        b.setAttribute('aria-pressed', String(chosen));
        if (!chosen) continue;
        const a = el('a', '', tr('mcp.preset.getKey'));
        a.href = preset.keys;
        a.target = '_blank';
        a.rel = 'noopener noreferrer';
        hint.hidden = false;
        hint.append(tr(`mcp.preset.${preset.id}`), ' ', a);
      }
    };
    PRESETS.forEach((preset, index) => {
      const b = button(preset.name, () => { fill(preset); mark(); }, 'settings-ghost');
      b.dataset.preset = String(index);
      if (info?.servers.some((s) => s.id === preset.id)) {
        b.disabled = true;
        b.title = tr('mcp.preset.added');
      }
      box.append(b);
    });
    url.addEventListener('input', mark);
    mark();
    return [box, hint];
  }

  /** Add a server, or change `server`. A saved header's value is shown as its last four characters
   * and sent as null (keep it) unless retyped. */
  function serverForm(server) {
    const form = el('form', 'cedar-mcp-form');
    const close = () => { formFor = null; render(); };
    form.append(el('h4', '', server ? server.label : tr('mcp.add')));
    const id = input(server?.id);
    id.disabled = !!server;
    id.placeholder = 'github';
    const label = input(server?.label);
    label.placeholder = 'GitHub';
    const url = input(server?.url, 'url');
    url.placeholder = 'https://mcp.example.com/mcp';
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
    const enabledText = el('span');
    enabledText.append(el('span', '', tr('mcp.field.enabled')), el('small', '', tr('mcp.hint.enabled')));
    enabledField.append(enabled, enabledText);

    if (!server) {
      form.append(...presetPicker(url, (preset) => {
        label.value = preset.name;
        id.value = preset.id;
        url.value = preset.url;
        // A key typed for another server is not this one's.
        rows.length = 0;
        headerRows.replaceChildren();
        const entry = addHeader(preset.header);
        entry.scheme = preset.scheme;
        entry.v.placeholder = preset.key;
        oauthOn.checked = false;
        showOauth();
        result.textContent = '';
        entry.v.focus();
      }));
    }

    const pair = (...children) => { const d = el('div', 'cedar-mcp-pair'); d.append(...children); return d; };
    form.append(pair(field('mcp.field.label', label), field('mcp.field.id', id, server ? null : 'mcp.hint.id')));
    form.append(field('mcp.field.url', url));

    // Headers: a fieldset, since its rows hold two inputs each and the label can't name both.
    const headerSet = el('fieldset', 'cedar-mcp-headers');
    headerSet.append(el('legend', 'cedar-set-field-head', tr('mcp.field.headers')));
    const headerRows = el('div', 'cedar-mcp-header-rows');
    const rows = [];
    const addHeader = (name = '', saved = null) => {
      const r = el('div', 'cedar-mcp-header');
      const n = input(name);
      n.placeholder = 'Authorization';
      const v = input('', 'password');
      v.placeholder = saved ? `••••${saved}` : 'Bearer …';
      const entry = { n, v, saved };
      const remove = button('✕', () => { r.remove(); rows.splice(rows.indexOf(entry), 1); }, 'cedar-mcp-remove');
      remove.setAttribute('aria-label', tr('mcp.header.remove'));
      remove.title = tr('mcp.header.remove');
      n.setAttribute('aria-label', tr('mcp.header.name'));
      v.setAttribute('aria-label', tr('mcp.header.value'));
      r.append(n, v, remove);
      rows.push(entry);
      headerRows.append(r);
      return entry;
    };
    for (const h of server?.headers || []) addHeader(h.name, h.last4 || '');
    const addBtn = button(`+ ${tr('mcp.header.add')}`, () => addHeader().n.focus(), 'settings-link cedar-mcp-add-header');
    headerSet.append(headerRows, addBtn, el('small', 'cedar-set-field-note', tr('mcp.hint.headers')));
    form.append(headerSet);

    // Signing in with OAuth, as the client the admin registered with the server's authorization
    // server. A saved secret is kept unless retyped.
    const oauthOn = el('input');
    oauthOn.type = 'checkbox';
    oauthOn.checked = !!server?.oauth;
    const oauthField = el('label', 'cedar-set-check');
    oauthField.append(oauthOn, el('span', '', tr('mcp.oauth.use')));
    const clientId = input(server?.oauth?.client_id);
    // The authorization server the client is registered with: cedar signs in there only.
    const issuer = input(server?.oauth?.issuer, 'url');
    issuer.placeholder = 'https://sso.example.com';
    const clientSecret = input('', 'password');
    clientSecret.placeholder = server?.oauth?.secret_saved ? '••••' : tr('mcp.oauth.secretNone');
    const scope = input(server?.oauth?.scope);
    scope.placeholder = tr('mcp.oauth.scopeNone');
    const oauthBox = el('div', 'cedar-mcp-oauth');
    oauthBox.append(
      pair(field('mcp.oauth.clientId', clientId), field('mcp.oauth.issuer', issuer, 'mcp.oauth.issuerHint')),
      pair(field('mcp.oauth.clientSecret', clientSecret), field('mcp.oauth.scope', scope, 'mcp.oauth.scopeHint')),
    );
    if (info?.redirect_uri) {
      oauthBox.append(note(tr('mcp.oauth.help', { uri: info.redirect_uri })));
      if (plainHttpElsewhere(info.redirect_uri)) oauthBox.append(note(tr('mcp.oauth.redirectHttp'), 'cedar-set-note cedar-set-warn'));
    }
    // Off, its fields are left out of the browser's checks: an issuer typed wrong would otherwise
    // stop Save without a word, from a field that can't be seen.
    const showOauth = () => {
      oauthBox.hidden = !oauthOn.checked;
      for (const i of [clientId, issuer, clientSecret, scope]) i.disabled = !oauthOn.checked;
    };
    showOauth();
    oauthOn.addEventListener('change', showOauth);
    form.append(oauthField, oauthBox);
    form.append(pair(field('mcp.field.tools', tools, 'mcp.hint.tools'), field('mcp.field.approvals', approvals)));
    form.append(enabledField);

    const headers = (forProbe) => {
      const out = {};
      for (const { n, v, saved, scheme } of rows) {
        const name = n.value.trim();
        if (!name) continue;
        if (v.value) out[name] = withScheme(v.value, name.toLowerCase() === 'authorization' && scheme);
        else if (saved !== null && !forProbe) out[name] = null;
      }
      return out;
    };
    const result = el('p', 'cedar-set-note cedar-mcp-result');
    const acts = el('div', 'cedar-mcp-actions');
    const test = button(tr('mcp.test'), async () => {
      result.textContent = '';
      result.className = 'cedar-set-note cedar-mcp-result';
      test.disabled = true;
      const found = await attempt(() => adminApi('POST', '/probe', { url: url.value.trim(), headers: headers(true) }));
      test.disabled = false;
      if (!found) return;
      const s = found.server || {};
      const version = [s.name || s.server_name, s.version || s.server_version, s.era].filter(Boolean).join(' ');
      result.textContent = `✓ ${tr('mcp.test.ok', { version, count: (found.tools || []).length })}`;
      result.classList.add('ok');
    }, 'settings-ghost');
    const save = button(tr('mcp.save'), () => form.requestSubmit(), 'primary cedar-mcp-btn');
    acts.append(result, button(tr('settings.cancel'), close, 'settings-ghost'), test, save);
    form.append(acts);
    form.addEventListener('submit', async (e) => {
      e.preventDefault();
      const body = {
        label: label.value.trim(),
        url: url.value.trim(),
        headers: headers(false),
        tools: tools.value.split(',').map((t) => t.trim()).filter(Boolean),
        approvals: approvals.value,
        enabled: enabled.checked,
      };
      if (oauthOn.checked) {
        body.oauth = { client_id: clientId.value.trim(), issuer: issuer.value.trim(), scope: scope.value.trim() || null };
        if (clientSecret.value) body.oauth.client_secret = clientSecret.value;
      } else if (server?.oauth) {
        body.oauth = null;
      }
      const target = server ? server.id : id.value.trim();
      save.disabled = true;
      const saved = await attempt(() => adminApi('PUT', seg(target), body));
      save.disabled = false;
      if (saved === undefined) return;
      formFor = null;
      reviewing = target;
      // Its tools are listed once cedar is signed in.
      if (saved?.oauth && !saved.oauth.signed_in) deps.toast(tr('mcp.oauth.signInNext', { server: saved.label }));
      await changed();
    });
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
    const box = el('div', 'cedar-set-block cedar-mcp-review');
    const head = el('div', 'cedar-set-block-head');
    head.append(el('h3', 'cedar-mcp-title', tr('mcp.review.title', { server: server.label })));
    head.append(button(tr('mcp.review.close'), () => { reviewing = null; render(); }, 'settings-ghost'));
    box.append(head);
    const list = el('div', 'cedar-set-tools cedar-mcp-tools');
    box.append(list);
    const reload = async () => {
      const data = await attempt(() => adminApi('GET', `${seg(server.id)}/tools`));
      if (!data) return;
      list.replaceChildren();
      const waiting = data.tools.filter((t) => t.status === 'pending' && !t.problem);
      if (waiting.length) {
        list.append(button(`${tr('mcp.review.approveAll')} (${waiting.length})`, async () => {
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
        }, 'primary cedar-mcp-btn cedar-mcp-approve-all'));
      }
      if (!data.tools.length) list.append(note(tr('mcp.review.none')));
      for (const t of data.tools) list.append(toolRow(server, t, reload));
    };
    await reload();
    return box;
  }

  // -- the page ----------------------------------------------------------------------------------

  async function render() {
    const target = section;
    if (!target) return;
    const mine = ++renders;
    // The page's header already says what MCP servers are (`description` below).
    target.replaceChildren();
    if (!adminToken()) {
      renderShared(target);
      return;
    }
    if (connections) target.append(connections);
    if (!info) return;
    if (!info.enabled) { target.append(note(tr('mcp.status.disabled'))); return; }
    const block = el('div', 'cedar-set-block cedar-mcp-servers');
    block.append(serversHead(!info.servers.length));
    if (formFor === 'new') block.append(serverForm(null));
    else if (!info.servers.length) block.append(note(tr('mcp.empty')));
    serverList = el('div', 'cedar-set-models');
    for (const s of info.servers) {
      // The server being changed: its form stands where its card was.
      serverList.append(formFor === s.id && s.source !== 'file' ? serverForm(s) : serverRow(s));
    }
    block.append(serverList);
    target.append(block);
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

  /** A server as a card, like an admin's (serverRow), with its approved tools instead of buttons. */
  function sharedServer(server) {
    const row = el('div', 'cedar-set-integration cedar-mcp-server cedar-mcp-shared');
    row.dataset.id = server.id;
    if (server.status === 'disabled') row.classList.add('off');
    const main = el('div', 'cedar-set-integration-main');
    const name = el('div', 'cedar-mcp-name');
    name.append(el('strong', '', server.label || server.id), statusPill({ ...server, enabled: server.status !== 'disabled' }));
    main.append(name);
    if (!server.tools.length) {
      main.append(el('small', 'cedar-mcp-counts', tr('mcp.shared.noTools')));
      row.append(main);
      return row;
    }
    const list = el('div', 'cedar-mcp-shared-tools');
    for (const t of server.tools) {
      const item = el('div', 'cedar-mcp-shared-tool');
      const top = el('div', 'cedar-mcp-head');
      top.append(el('code', '', t.name));
      top.append(el('span', t.writes ? 'cedar-set-warn' : '', tr(`mcp.review.effects.${t.writes ? 'write' : 'read'}`)));
      item.append(top);
      // cedar starts the description with "[<label>, third-party MCP server]" for the model.
      const text = (t.description || '').replace(/^\[[^\]]*\]\s*/, '');
      if (text) item.append(note(text, 'cedar-set-note cedar-mcp-shared-desc'));
      list.append(item);
    }
    main.append(list);
    row.append(main);
    return row;
  }

  function renderShared(target) {
    if (!shared) {
      target.append(note(tr('settings.loading')));
    } else if (!shared.servers.length) {
      target.append(note(tr('mcp.shared.none')));
    } else {
      target.append(note(tr('mcp.shared.intro')));
      const list = el('div', 'cedar-set-models');
      for (const s of shared.servers) list.append(sharedServer(s));
      target.append(list);
    }
    if (unlockCard) target.append(unlockCard);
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
    showCards(fresh);
    toolsChanged();
  }

  /** Show `fresh` (the servers as cedar-chat gives them) on their cards and in the nav. */
  function showCards(fresh) {
    info = fresh;
    // The cards only: a form open beside them keeps what was typed into it.
    for (const s of info.servers) serverList?.querySelector(`.cedar-mcp-server[data-id="${CSS.escape(s.id)}"]`)?.replaceWith(serverRow(s));
    shell()?.refresh('mcp');
  }

  /** Show the tools of the server `reviewing` names below the cards, in place of those shown, as
   * render() does, without drawing the page anew. */
  async function showReview() {
    const server = info?.servers.find((s) => s.id === reviewing);
    if (!section || !server) return;
    const mine = renders;
    const review = await reviewSection(server);
    if (mine !== renders) return;  // a render since drew the page, these tools included
    const shown = section.querySelector('.cedar-mcp-review');
    if (shown) shown.replaceWith(review); else section.append(review);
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
      if (e.status === 403) {
        // Not the admin token: ask for it again. The page is drawn anew once it is forgotten.
        unlockError = e.message;
        cedarSettings.lock();
        return;
      }
      section?.replaceChildren(...(connections ? [connections] : []), note(e.message, 'cedar-set-error'));
      return;
    }
    await render();
    shell()?.refresh('mcp');
  }

  /** The form that takes the admin token, or, where the server has none, how to set one. */
  function unlock() {
    if (deps.config().admin_enabled) return cedarSettings.unlockForm(unlockError);
    const admin = el('div', 'cedar-mcp-shared-admin');
    admin.append(note(tr('mcp.shared.admin')), button(tr('slack.openServer'), () => shell()?.go('server'), 'settings-ghost cedar-mcp-unlock'));
    return admin;
  }

  /** Draw the page anew, the connections above the servers included. */
  async function renderPage(target) {
    section = target;
    if (adminToken()) unlockError = '';
    connections = adminToken() ? el('div') : null;
    unlockCard = adminToken() ? null : unlock();
    await Promise.all([load(), connections && cedarSettings.renderConnections(connections)]);
  }

  function summary() {
    if (!adminToken()) {
      if (!shared) return null;
      return shared.servers.length
        ? { text: tr('mcp.summary.servers', { count: shared.servers.length }), kind: 'ok' }
        : tr('mcp.summary.none');
    }
    if (!info) return null;
    if (!info.servers?.length) return tr('mcp.summary.none');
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
    // The admin token was typed, here or under Settings → Server, or forgotten.
    document.addEventListener('cedar-admin-changed', () => { if (section) renderPage(section); });
  }

  /** After "Sign in", the authorization server's redirect lands on /?mcp=…: report it, and open
   * this page on the server's tools, which now wait for review. */
  function reportRedirect() {
    const params = new URLSearchParams(location.search);
    const outcome = params.get('mcp');
    if (!outcome) return;
    history.replaceState(null, '', location.pathname + location.hash);
    deps.toast(outcome === 'connected' ? tr('mcp.oauth.connected') : tr('mcp.oauth.failed', { error: params.get('message') || '' }));
    if (params.get('server')) reviewing = params.get('server');
    const btn = document.getElementById('settings-btn');
    if (btn) { btn.dataset.page = 'mcp'; btn.click(); }
  }

  function init(helpers) {
    deps = helpers;
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', bind);
    else bind();
  }

  /** Call once the app has its config and access token: reports the outcome of a "Sign in". */
  function start() {
    reportRedirect();
  }

  // `signIn` also serves Settings → Tools, whose "Connect" signs an MCP server in.
  return { init, start, signIn: (id) => signIn(info?.servers?.find((s) => s.id === id) || { id }) };
})();
