'use strict';

// Settings that change what the agent can do, shared by every UI. Three pieces, the first two
// pages of the Settings dialog that settings-shell.js frames:
//
//   - The "Tools" and "Model & prompt" pages: which of cedar's tool groups new conversations
//     get, the default model, turn limit and system prompt (GET/PUT /api/settings). Both edit one
//     draft and save it through the dialog's footer.
//   - The "Server" page, for admins only (CHAT_ADMIN_TOKEN): the models cedar has registered
//     (each with its server, API key and reasoning levels), the engines its web search can use
//     (SearXNG, Linkup, Brave Search) and which one it does, its Best Buy and SerpApi keys and its
//     Google account. The admin token is kept for this browser session and sent as X-Admin-Token. A
//     change to the models reloads cedarModels (models.js) and dispatches `cedar-models-changed`
//     on `document`, so the apps refill their pickers.
//   - A "Tools" button next to the model pickers that changes the tools of one conversation
//     (PUT /api/conversations/{id}/tools). In a new chat the choice is applied when it is created.
//
// Each app hands over its helpers through cedarSettings.init():
//
//   api(method, path, body) -> Promise<json>   the app's /api client (sends the access token)
//   authHeaders() -> object                    the access token header, for the admin calls
//   toast(message)                             a short notice
//   config() -> object                         /api/config (admin_enabled, models_access)
//   current() -> conversation | null           the open conversation
//   anchor                                     the element the Tools button goes after (the reasoning picker)

const cedarSettings = (() => {
  const ADMIN_KEY = 'cedar-chat-admin';
  /** The tool groups that act for a connected account (Google's or Slack's); their single tools can be chosen. */
  const GOOGLE_GROUPS = ['gmail', 'calendar', 'drive', 'sheets', 'slides', 'tasks', 'slack'];
  // A model's reply limit when it is registered without one, and the highest cedar takes.
  const DEFAULT_MAX_TOKENS = 16384;
  const MAX_MAX_TOKENS = 1000000;
  // How long cedar waits for one reply (src/llm.rs), in seconds.
  const REPLY_SECONDS = 300;
  // The context Cedar runs its llama.cpp models with (CONTEXT in llama/src/catalog.rs): the
  // conversation and the reply share it, so a reply limit above it gains nothing.
  const LLAMA_CONTEXT = 32768;
  // How often an open Settings page reads a model server's numbers again, in milliseconds.
  const STATS_EVERY_MS = 10000;
  const ALL = '*';

  let deps = null;
  let catalog = null;       // /api/tools, once loaded
  let prefs = null;         // /api/settings
  let pending = undefined;  // tools chosen in a new chat before it exists (undefined: none)
  let chip = null;
  let menu = null;
  let integrationsSection = null;

  // -- helpers -----------------------------------------------------------------------------------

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

  function note(text, className = 'cedar-set-note') {
    return el('p', className, text);
  }

  function adminToken() {
    try { return sessionStorage.getItem(ADMIN_KEY) || ''; } catch { return ''; }
  }

  let memoryAdmin = '';  // used when sessionStorage is unavailable

  function setAdminToken(token) {
    try {
      if (token) sessionStorage.setItem(ADMIN_KEY, token);
      else sessionStorage.removeItem(ADMIN_KEY);
    } catch { /* then it lasts until the page is reloaded */ }
    memoryAdmin = token;
    // Pages of other files (MCP servers) draw themselves again once the token changes.
    document.dispatchEvent(new CustomEvent('cedar-admin-changed'));
  }

  async function adminApi(method, path, body) {
    const headers = { ...deps.authHeaders(), 'X-Admin-Token': adminToken() || memoryAdmin };
    if (body !== undefined) headers['Content-Type'] = 'application/json';
    const res = await fetch(`/api${path}`, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
    if (res.status === 204) return null;
    const data = await res.json().catch(() => null);
    if (!res.ok) {
      const err = new Error(data?.error?.message || tr('settings.requestFailed', { status: res.status }));
      err.status = res.status;
      throw err;
    }
    return data;
  }

  async function loadCatalog(force) {
    if (!catalog || force) catalog = await deps.api('GET', '/tools');
    return catalog;
  }

  // -- tool selection ----------------------------------------------------------------------------
  //
  // A selection is what cedar takes: group ids ("weather"), single tool names ("gmail_get_thread"),
  // or null for every tool. In the UI each group is fully on, partly on (some of its tools), or off.

  /** The catalog's groups, each one's children (an MCP server's group) right after it: cedar lists
   * them last. */
  function groups() {
    const all = catalog?.groups || [];
    const top = all.filter((g) => !g.parent || !all.some((p) => p.id === g.parent));
    return top.flatMap((g) => [g, ...all.filter((c) => c.parent === g.id)]);
  }

  /** The groups under `id` in the catalog (an MCP server's group is under `mcp`). */
  function childrenOf(id) {
    return groups().filter((g) => g.parent === id);
  }

  /** A parent group from its children: 'all' or 'none' when they all are, else their tools that are on. */
  function fromChildren(state, id) {
    const values = childrenOf(id).map((c) => [c, state.get(c.id)]);
    if (values.every(([, v]) => v === 'all')) return 'all';
    if (values.every(([, v]) => v === 'none')) return 'none';
    const on = new Set();
    for (const [c, v] of values) {
      if (v === 'all') for (const t of c.tools || []) on.add(t.name);
      else if (v instanceof Set) for (const t of v) on.add(t);
    }
    return on;
  }

  /** Turns a group on ('all') or off ('none'), its children with it, and its parent after them. */
  function setGroup(state, g, value) {
    state.set(g.id, value);
    for (const c of childrenOf(g.id)) state.set(c.id, value);
    if (g.parent) state.set(g.parent, fromChildren(state, g.parent));
  }

  /** Per group: 'all', 'none', or a Set of the tool names that are on. */
  function decode(tools) {
    const state = new Map();
    const every = !tools || tools.includes(ALL);
    for (const g of groups()) {
      if (g.parent) {
        if (every || tools.includes(g.id) || tools.includes(g.parent)) { state.set(g.id, 'all'); continue; }
        const some = new Set(tools.filter((t) => (g.tools || []).some((x) => x.name === t)));
        state.set(g.id, some.size ? some : 'none');
        continue;
      }
      if (every || tools.includes(g.id)) { state.set(g.id, 'all'); continue; }
      const some = new Set(tools.filter((t) => t.startsWith(`${g.id}_`) || (g.tools || []).some((x) => x.name === t)));
      state.set(g.id, some.size ? some : 'none');
    }
    for (const g of groups()) if (childrenOf(g.id).length) state.set(g.id, fromChildren(state, g.id));
    return state;
  }

  /**
   * Back to a selection; null when every group is fully on, so later groups are on too. A parent
   * that is fully on is named alone; otherwise its children speak for themselves.
   */
  function encode(state) {
    if ([...state.values()].every((v) => v === 'all')) return null;
    const byId = new Map(groups().map((g) => [g.id, g]));
    const out = [];
    for (const [id, v] of state) {
      const g = byId.get(id);
      if (g?.parent) {
        if (state.get(g.parent) === 'all') continue;
        if (v === 'all') out.push(id);
        else if (v instanceof Set) out.push(...v);
      } else if (childrenOf(id).length) {
        if (v === 'all') out.push(id);
      } else if (v === 'all') out.push(id);
      else if (v instanceof Set) out.push(...v);
    }
    return out;
  }

  function sameSelection(a, b) {
    const norm = (t) => (t === null || t === undefined || t.includes?.(ALL) ? ALL : [...t].sort().join(','));
    return norm(a) === norm(b);
  }

  function writesIn(group) {
    return (group.tools || []).filter((t) => t.writes).map((t) => t.name);
  }

  /** Ask before switching on tools that send or change things. */
  async function confirmWrites(names) {
    if (!names.length) return true;
    return cedarConfirm(tr('settings.confirmWrites', { tools: names.join('\n') }), { ok: tr('settings.allow') });
  }

  /** Checkboxes for every group (and the single tools of Gmail and Calendar); calls onChange(state). */
  function toolPicker(state, onChange, { detailed }) {
    const list = el('div', 'cedar-set-tools');
    const boxes = new Map();
    // A parent's box and its children's follow one another.
    const sync = () => {
      for (const [id, b] of boxes) {
        const v = state.get(id);
        b.checked = v !== 'none';
        b.indeterminate = v instanceof Set;
      }
    };
    for (const g of groups()) {
      const row = el('div', `cedar-set-tool${g.available ? '' : ' unavailable'}${g.parent ? ' child' : ''}`);
      const label = el('label', 'cedar-set-check');
      const box = el('input');
      box.type = 'checkbox';
      const v = state.get(g.id);
      box.checked = v !== 'none';
      box.indeterminate = v instanceof Set;
      const text = el('span');
      text.append(el('strong', '', g.label));
      const sub = g.available
        ? (g.tools?.length ? g.tools.map((t) => t.name).join(', ') : tr('settings.tools.pending'))
        : g.reason || tr('settings.tools.notOffered');
      text.append(el('small', '', sub));
      label.append(box, text);
      row.append(label);
      boxes.set(g.id, box);
      box.addEventListener('change', async () => {
        const kids = childrenOf(g.id);
        const writes = kids.length ? kids.flatMap(writesIn) : writesIn(g);
        if (box.checked && !(await confirmWrites(writes))) { box.checked = false; return; }
        setGroup(state, g, box.checked ? 'all' : 'none');
        sync();
        onChange(state);
      });

      const single = detailed && GOOGLE_GROUPS.includes(g.id) && g.tools?.length;
      if (single) {
        const details = el('details', 'cedar-set-single');
        details.open = v instanceof Set;
        details.append(el('summary', '', tr('settings.tools.chooseSingle')));
        const inner = el('div', 'cedar-set-single-list');
        for (const t of g.tools) {
          const l = el('label', 'cedar-set-check small');
          const b = el('input');
          b.type = 'checkbox';
          b.checked = v === 'all' || (v instanceof Set && v.has(t.name));
          l.append(b, el('span', '', t.name));
          if (t.writes) l.append(el('span', 'cedar-set-warn', tr('settings.tools.writes')));
          b.addEventListener('change', async () => {
            if (b.checked && t.writes && !(await confirmWrites([t.name]))) { b.checked = false; return; }
            const cur = state.get(g.id);
            const set = cur === 'all' ? new Set(g.tools.map((x) => x.name)) : cur instanceof Set ? new Set(cur) : new Set();
            if (b.checked) set.add(t.name); else set.delete(t.name);
            state.set(g.id, set.size === 0 ? 'none' : set.size === g.tools.length ? 'all' : set);
            onChange(state);
          });
          inner.append(l);
        }
        details.append(inner);
        row.append(details);
      } else if (g.tools?.some((t) => t.writes)) {
        row.append(el('span', 'cedar-set-warn', tr('settings.tools.includesWrites')));
      }
      list.append(row);
    }
    return list;
  }

  // -- Settings: the Tools page and the Model & prompt page --------------------------------------
  //
  // Both pages edit one draft of /api/settings and save it with the same PUT, so saving from
  // either page saves both. The draft is reset every time the dialog opens (each page's render
  // runs then); `loading` shares the one fetch between the two renders. When what cedar offers
  // changes while it is open, refreshTools repaints the Tools page from the draft.

  const shell = () => (typeof cedarSettingsShell === 'undefined' ? null : cedarSettingsShell);

  let draft = null;        // { tools, model, system, max_turns, plan, plan_confirm }, what the pages have edited
  let toolState = null;    // decode(draft.tools), the Tools page's working copy; null until loaded
  let editingPrompt = false;
  let loading = null;      // the fetch shared by the two pages while the dialog opens
  let toolsSection = null;
  let modelSection = null;

  async function loadPrefs() {
    if (!loading) {
      toolState = null;
      loading = Promise.all([loadCatalog(true), deps.api('GET', '/settings')]).then(([cat, p]) => {
        catalog = cat;
        prefs = p;
        draft = { tools: p.tools, model: p.model, system: p.system, max_turns: p.max_turns, plan: p.plan || 'auto', plan_confirm: p.plan_confirm };
        toolState = decode(p.tools);
        editingPrompt = !isDefaultPrompt();
      });
      loading.finally(() => { setTimeout(() => { loading = null; }, 0); });
    }
    return loading;
  }

  const defaultSystem = () => prefs?.defaults?.system ?? '';
  const isDefaultPrompt = () => (draft?.system ?? defaultSystem()).trim() === defaultSystem().trim();

  /** How many groups the Tools page has changed from the saved defaults. */
  function toolChanges() {
    const saved = decode(prefs.tools);
    let n = 0;
    for (const [id, v] of toolState) {
      if (childrenOf(id).length) continue; // on or off as its children are
      const s = saved.get(id);
      const same = v === s || (v instanceof Set && s instanceof Set && v.size === s.size && [...v].every((t) => s.has(t)));
      if (!same) n++;
    }
    return n;
  }

  async function renderTools(section) {
    toolsSection = section;
    section.replaceChildren(note(tr('settings.loading')));
    try { await loadPrefs(); } catch (e) {
      section.replaceChildren(note(tr('settings.loadFailed', { error: e.message }), 'cedar-set-error'));
      return;
    }
    await paintTools(section);
  }

  /** The Tools page from the loaded catalog and `toolState`. */
  async function paintTools(section) {
    const list = el('div', 'cedar-set-tools');
    const always = el('div', 'cedar-set-always');
    always.append(el('span', 'settings-eyebrow', tr('settings.tools.alwaysOn')), el('span', '', tr('settings.tools.alwaysOnList')));
    list.append(always);
    const changed = () => {
      draft.tools = encode(toolState);
      shell()?.setDirty('tools', toolChanges());
    };
    for (const part of toolSections(changed)) list.append(part);
    section.replaceChildren(list);
    const own = await ownGoogleRow();
    if (own && list.isConnected) list.before(own);
    const slack = await ownSlackRow();
    if (slack && list.isConnected) list.before(slack);
    const registry = await toolRegistryBlock();
    if (registry && list.isConnected) section.append(registry);
  }

  /** Above the tool list, for someone who is not the server's primary user: the Google account
   *  their own messages act for, which they connect themselves (no admin token). `null` for the
   *  primary user, whose account is the server's under Settings → MCP servers, on a server without
   *  Google, and on a chat server from before users had accounts of their own. */
  async function ownGoogleRow() {
    let g;
    try { g = await deps.api('GET', '/google'); } catch { return null; }
    if (g.server || !g.services?.length) return null;
    const names = g.services.map((s) => s[0].toUpperCase() + s.slice(1));
    const services = new Intl.ListFormat(cedarI18n.locale, { type: 'conjunction' }).format(names);
    const { row, main, side } = integrationRow(tr('settings.google.own'), tr('settings.google.desc', { services }));
    side.append(g.connected ? badge(g.account || tr('settings.google.connected'), 'ok') : badge(tr('settings.google.notConnected')));
    if (g.missing_scopes?.length) {
      const scopes = g.missing_scopes.map((s) => s.replace('https://www.googleapis.com/auth/', ''));
      main.append(el('small', 'cedar-set-hint cedar-set-warn-text', tr('settings.google.missingScopes', { scopes: scopes.join(', ') })));
    }
    if (!g.available && !g.connected) main.append(el('small', 'cedar-set-hint', tr('settings.google.ownUnavailable')));
    // Without a client on the server, an account can still bring its own.
    if (g.connected || g.accounts?.length || !g.available) {
      const more = moreGoogle(g, {
        client: g.client,
        connect: (body) => goSignIn((q) => deps.api('POST', `/google/accounts/connect${q}`, body)),
        remove: async (id) => { await deps.api('DELETE', `/google/accounts/${encodeURIComponent(id)}`); refreshTools(); },
      });
      if (more) row.append(more);
    }
    if (g.connected) {
      side.append(button(tr('settings.google.disconnect'), async () => {
        if (!(await cedarConfirm(tr('settings.google.confirmDisconnect'), { ok: tr('settings.google.disconnect') }))) return;
        try {
          await deps.api('DELETE', '/google');
          refreshTools();
        } catch (err) { deps.toast(err.message); }
      }));
    }
    if (g.available) {
      side.append(button(g.connected ? tr('settings.google.reconnect') : tr('settings.google.connect'), async () => {
        try {
          await goSignIn((q) => deps.api('POST', `/google/connect${q}`));
        } catch (err) { deps.toast(err.message); }
      }, g.connected ? 'copy-btn' : 'primary'));
    }
    return row;
  }

  /** Above the tool list: the Slack account one's own messages act for, which everyone connects
   *  themselves, the primary user too. `null` where Slack isn't set up for that and on a cedar
   *  from before it was possible. */
  async function ownSlackRow() {
    let k;
    try { k = await deps.api('GET', '/slack-account'); } catch { return null; }
    if (!k.available && !k.connected) return null;
    const { row, main, side } = integrationRow(tr('settings.slackAccount.own'), tr('settings.slackAccount.desc'));
    const who = [k.user, k.team].filter(Boolean).join(' · ');
    side.append(k.connected ? badge(who || tr('settings.google.connected'), 'ok') : badge(tr('settings.google.notConnected')));
    if (k.missing_scopes?.length) {
      main.append(el('small', 'cedar-set-hint cedar-set-warn-text', tr('settings.google.missingScopes', { scopes: k.missing_scopes.join(', ') })));
    }
    if (k.connected) {
      side.append(button(tr('settings.google.disconnect'), async () => {
        if (!(await cedarConfirm(tr('settings.slackAccount.confirmDisconnect'), { ok: tr('settings.google.disconnect') }))) return;
        try {
          await deps.api('DELETE', '/slack-account');
          refreshTools();
        } catch (err) { deps.toast(err.message); }
      }));
    }
    side.append(button(k.connected ? tr('settings.google.reconnect') : tr('settings.slackAccount.connect'), async () => {
      try {
        const app = window.__CEDAR_DESKTOP_APP__ === true;
        const { url } = await deps.api('POST', `/slack-account/connect${app ? '?browser=1' : ''}`);
        if (app) {
          cedarAskApp(`/__cedar-app/open?url=${encodeURIComponent(url)}`);
          deps.toast(tr('settings.slackAccount.continueInBrowser'));
        } else location.assign(url);
      } catch (err) { deps.toast(err.message); }
    }, k.connected ? 'copy-btn' : 'primary'));
    return row;
  }

  /** Under the tool list: the community registry's tools, with a link to it, to install from.
   *  `null` without the admin token (its address and its tools come from cedar's admin API) or
   *  when cedar has no registry. */
  async function toolRegistryBlock() {
    if (!deps.config().admin_enabled || !unlocked()) return null;
    const market = await marketplaceBlock();
    if (!market) return null;
    const b = el('div', 'cedar-set-block');
    const head = el('div', 'cedar-set-block-head');
    head.append(el('span', 'settings-eyebrow', tr('settings.registry.title')));
    const url = registryPage(lastRegistry);
    if (url) {
      const link = el('a', 'settings-link', tr('settings.registry.open'));
      link.href = url;
      link.target = '_blank';
      link.rel = 'noreferrer';
      head.append(link);
    }
    b.append(head, market);
    return b;
  }

  /** The registry's page on GitHub for an index at raw.githubusercontent.com, else the index. */
  function registryPage(index) {
    const m = /^https:\/\/raw\.githubusercontent\.com\/([^/]+)\/([^/]+)\/([^/]+)\/(?:(.+)\/)?index\.json$/.exec(index || '');
    if (!m) return index || '';
    return `https://github.com/${m[1]}/${m[2]}/tree/${m[3]}${m[4] ? `/${m[4]}` : ''}`;
  }

  // The Tools page's headings, in order, with the groups under each; a group cedar adds later, an
  // MCP server's and personal tools land under the last one.
  const TOOL_SECTIONS = [
    { id: 'web', groups: ['web_search', 'web_fetch', 'weather', 'maps', 'recipes', 'transit', 'flights', 'stocks', 'products'] },
    { id: 'assist', groups: ['ask_user', 'follow_up', 'feedback', 'help', 'memory', 'records', 'actions', 'skills'] },
    { id: 'computer', groups: ['browser', 'computer', 'transcription', 'text_to_speech', 'image_generation'] },
    { id: 'google', groups: ['gmail', 'calendar', 'drive', 'sheets', 'slides', 'tasks'] },
    { id: 'services', groups: [] },
  ];

  // What sets each row's switch from `toolState`, by group: a parent's and its children's follow
  // one another.
  const switches = new Map();

  /**
   * The tool rows under their headings. What is switched off for the whole Cedar, which nobody
   * can change from this page, is folded into one line at the end of its heading; Google, which
   * is one account behind six rows, has its Connect once, beside the heading.
   */
  function toolSections(onChange) {
    const sectionOf = (g) => {
      const id = g.parent && groups().some((p) => p.id === g.parent) ? g.parent : g.id;
      return TOOL_SECTIONS.find((sec) => sec.groups.includes(id)) || TOOL_SECTIONS[TOOL_SECTIONS.length - 1];
    };
    switches.clear();
    const out = [];
    for (const sec of TOOL_SECTIONS) {
      const mine = groups().filter((g) => sectionOf(g) === sec);
      if (!mine.length) continue;
      const head = el('div', 'cedar-set-group-head');
      head.append(el('span', 'settings-eyebrow', tr(`settings.tools.group.${sec.id}`)));
      out.push(head);
      const once = sec.id === 'google' && mine.some((g) => !g.available && missing(g).connect === 'google');
      if (once) {
        const side = el('span', 'cedar-set-row-side', tr('settings.tools.needsGoogle'));
        const panel = el('div', 'cedar-set-connect');
        side.append(connectButton('google', panel));
        head.append(side);
        out.push(panel);
      }
      const off = [];
      for (const g of mine) {
        const why = g.available ? null : missing(g);
        if (why && !why.connect && !why.page) off.push(g);
        else out.push(toolRow(g, onChange, once && why?.connect === 'google'));
      }
      if (off.length) {
        const fold = el('details', 'cedar-set-offlist');
        const names = new Intl.ListFormat(cedarI18n.locale, { type: 'conjunction' }).format(off.map((g) => g.label));
        fold.append(el('summary', '', tr('settings.tools.turnedOffList', { tools: names })));
        for (const g of off) fold.append(toolRow(g, onChange, false, true));
        out.push(fold);
      }
    }
    return out;
  }

  /** The Connect button of an ability, or another `label` for one that works already, which opens
   *  `panel` (hidden until then) with the key's form. */
  function connectButton(kind, panel, label = tr('settings.tools.connect')) {
    panel.hidden = true;
    const connect = button(label, () => {
      panel.hidden = !panel.hidden;
      connect.setAttribute('aria-expanded', String(!panel.hidden));
      if (!panel.hidden) connectPanel(kind, panel);
    }, 'settings-ghost cedar-set-connect-btn');
    connect.setAttribute('aria-expanded', 'false');
    return connect;
  }

  /** "1 of 2 on" for a group that is partly on: how many of its children are, or of its own tools. */
  function partOn(g) {
    const v = toolState.get(g.id);
    if (!(v instanceof Set)) return '';
    const kids = childrenOf(g.id);
    const parts = kids.length ? kids.map((c) => toolState.get(c.id) !== 'none') : (g.tools || []).map((t) => v.has(t.name));
    return parts.length ? tr('settings.tools.partOn', { on: parts.filter(Boolean).length, count: parts.length }) : '';
  }

  /** One switch row of the Tools page. `quiet` leaves out why it isn't there and its Connect (the
   *  heading above has both); `spelled` gives the server's own reason in place of the plain one. */
  function toolRow(g, onChange, quiet = false, spelled = false) {
    const row = el('div', `cedar-set-row${g.available ? '' : ' unavailable'}`);
    const sw = el('button', 'cedar-set-switch');
    sw.type = 'button';
    sw.setAttribute('role', 'switch');
    sw.setAttribute('aria-label', g.label);
    const main = el('div', 'cedar-set-row-main');
    const sub = el('span', 'cedar-set-row-sub');
    const side = el('span', 'cedar-set-row-side');
    const single = GOOGLE_GROUPS.includes(g.id) && g.tools?.length;
    const part = el('span', `cedar-set-row-part${single ? '' : ' cedar-set-row-sub'}`);
    let singles = null;
    const syncSwitch = () => {
      const v = toolState.get(g.id);
      sw.setAttribute('aria-checked', String(v !== 'none'));
      part.textContent = partOn(g) || (single ? tr('settings.tools.count', { count: g.tools.length }) : '');
      part.hidden = !part.textContent;
      if (singles) {
        for (const box of singles.querySelectorAll('input')) box.checked = v === 'all' || (v instanceof Set && v.has(box.value));
      }
    };
    sw.addEventListener('click', async () => {
      const on = toolState.get(g.id) === 'none';
      if (on && !(await confirmWrites(writesIn(g)))) return;
      setGroup(toolState, g, on ? 'all' : 'none');
      for (const sync of switches.values()) sync();
      onChange();
    });
    switches.set(g.id, syncSwitch);
    main.append(el('span', 'cedar-set-row-name', g.label));
    if (!single) main.append(part);
    let panel = null;
    if (!g.available) {
      // Said plainly, with a way to set it up where there is one; the server's own wording
      // (which key, which flag) is for expert mode and the tooltip.
      const why = missing(g);
      if (!spelled) {
        sub.textContent = g.reason || '';
        sub.classList.add('dbg');
      }
      if (!quiet) side.textContent = spelled ? g.reason || why.text : why.text;
      side.title = g.reason || '';
      if (why.connect && !quiet) {
        panel = el('div', 'cedar-set-connect');
        side.append(connectButton(why.connect, panel));
      } else if (why.page) {
        // Set up on a page of its own (where recordings are written down, text is read aloud, pictures are made).
        side.append(button(tr('settings.tools.setUp'), () => (why.half ? cedarVoice.openPage(why.half) : shell()?.go(why.page)), 'settings-ghost cedar-set-connect-btn'));
      }
    } else if (single) {
      sub.append(part, ' · ');
      const choose = el('button', 'settings-link', tr('settings.tools.chooseSingleLower'));
      choose.type = 'button';
      choose.setAttribute('aria-expanded', 'false');
      sub.append(choose);
      singles = el('div', 'cedar-set-single-list');
      singles.hidden = !(toolState.get(g.id) instanceof Set);
      choose.setAttribute('aria-expanded', String(!singles.hidden));
      choose.addEventListener('click', () => { singles.hidden = !singles.hidden; choose.setAttribute('aria-expanded', String(!singles.hidden)); });
      for (const t of g.tools) {
        const l = el('label', 'cedar-set-check small');
        const b = el('input');
        b.type = 'checkbox';
        b.value = t.name;
        l.append(b, el('span', '', t.name));
        if (t.writes) l.append(el('span', 'cedar-set-warn', tr('settings.tools.writes')));
        b.addEventListener('change', async () => {
          if (b.checked && t.writes && !(await confirmWrites([t.name]))) { b.checked = false; return; }
          const cur = toolState.get(g.id);
          const set = cur === 'all' ? new Set(g.tools.map((x) => x.name)) : cur instanceof Set ? new Set(cur) : new Set();
          if (b.checked) set.add(t.name); else set.delete(t.name);
          toolState.set(g.id, set.size === 0 ? 'none' : set.size === g.tools.length ? 'all' : set);
          syncSwitch();
          onChange();
        });
        singles.append(l);
      }
    } else if (g.tools?.length) {
      // The tools' own names mean something to whoever reads traces, and to nobody else.
      sub.textContent = g.tools.map((t) => t.name).join(', ');
      sub.classList.add('dbg');
      if (g.id === 'web_search' && deps.config().admin_enabled) {
        // Which engine it uses is chosen under Server too, but this is where people look for it.
        panel = el('div', 'cedar-set-connect');
        side.append(connectButton('search', panel, tr('settings.search.change')));
      }
    } else {
      sub.textContent = tr('settings.tools.pending');
    }
    if (g.available && g.tools?.some((t) => t.writes)) {
      side.textContent = tr('settings.tools.canWrite');
      side.classList.add('warn');
    }
    main.append(sub);
    // Switched off for good under External requests, whatever is ticked here.
    const off = (g.tools || []).filter((t) => t.off).map((t) => t.name);
    if (off.length) {
      const hard = el('span', 'cedar-set-row-sub cedar-set-row-off', `${tr('settings.tools.offElsewhere', { tools: off.join(', ') })} `);
      const go = el('button', 'settings-link', tr('settings.tools.offElsewhere.open'));
      go.type = 'button';
      go.addEventListener('click', () => cedarSettingsShell.go('egress'));
      hard.append(go);
      main.append(hard);
    }
    row.append(sw, main, side);
    syncSwitch();
    const under = singles || panel;
    if (!under) return row;
    const wrap = el('div');
    wrap.append(row, under);
    return wrap;
  }

  /** Why an ability isn't there, in plain words, and what "Connect" would set up ('' when only
   *  whoever runs this Cedar can turn it on), or the Settings `page` it is set up on
   *  (and which `half` of Voice). */
  function missing(g) {
    const reason = g.reason || '';
    const page = { transcription: 'voice', text_to_speech: 'voice', image_generation: 'pictures' }[g.id];
    if (page && /^Nobody chose/.test(reason)) return { text: tr('settings.tools.notSetUp'), connect: '', page, half: { transcription: 'in', text_to_speech: 'out' }[g.id] };
    // An MCP server Cedar isn't signed in to (any more): "Connect" signs it in.
    if (g.sign_in) return { text: tr('settings.tools.needsSignIn'), connect: g.id };
    if (/Google/.test(reason)) return { text: tr('settings.tools.needsGoogle'), connect: 'google' };
    if (/^Needs /.test(reason)) {
      return { text: tr('settings.tools.needsKey'), connect: { web_search: 'search', flights: 'serpapi', products: 'brave', slack: 'slack' }[g.id] || '' };
    }
    return { text: tr('settings.tools.turnedOff'), connect: '' };
  }

  /** Where the Tools page last drew the search engines. */
  let searchPanel = null;

  /**
   * What "Connect" opens under an ability: the key's own form, right there. Keys are the
   * server's, so a browser that may not save them yet is asked for the admin password first,
   * and a Cedar that takes no keys from the page says where they go instead.
   */
  async function connectPanel(kind, panel, error) {
    const cfg = deps.config();
    if (!cfg.admin_enabled) {
      panel.replaceChildren(note(tr('settings.tools.connectElsewhere')), button(tr('settings.tools.connectHow'), () => shell()?.go('server'), 'settings-ghost'));
      return;
    }
    if (!unlocked()) {
      const form = el('form', 'cedar-set-unlock');
      const input = el('input');
      input.type = 'password';
      input.autocomplete = 'off';
      input.placeholder = tr('settings.tools.connectPassword');
      input.setAttribute('aria-label', tr('settings.tools.connectPassword'));
      form.append(input, button(tr('settings.tools.connectContinue'), () => form.requestSubmit(), 'primary'));
      form.addEventListener('submit', (e) => {
        e.preventDefault();
        if (!input.value.trim()) return;
        setAdminToken(input.value.trim());
        shell()?.refresh('server');
        connectPanel(kind, panel);
      });
      const why = kind === 'search' ? 'settings.search.locked' : kind.startsWith('mcp:') ? 'settings.tools.connectMcpLocked' : 'settings.tools.connectLocked';
      panel.replaceChildren(note(tr(why)), ...(error ? [note(error, 'cedar-set-error')] : []), form);
      input.focus();
      return;
    }
    // Also tells a password cedar-chat refuses, which is then asked for again.
    panel.replaceChildren(note(tr('settings.loading')));
    let status;
    try {
      status = await adminApi('GET', '/integrations');
    } catch (e) {
      if (e.status === 403) {
        setAdminToken('');
        shell()?.refresh('server');
        await connectPanel(kind, panel, e.message);
      } else {
        panel.replaceChildren(note(e.message, 'cedar-set-error'));
      }
      return;
    }
    // An MCP server's sign-in (mcp.js): the browser goes to its authorization server and comes
    // back to Settings → MCP servers, on the server's tools.
    if (kind.startsWith('mcp:')) {
      panel.replaceChildren(note(tr('settings.tools.connectMcp')), button(tr('mcp.oauth.signIn'), () => cedarMcp.signIn(kind.slice(4)), 'primary'));
      return;
    }
    if (kind === 'google') {
      panel.replaceChildren(note(tr('settings.tools.connectGoogle')), button(tr('settings.tools.connectGoogleOpen'), () => openConnection('google'), 'settings-ghost'));
      return;
    }
    if (kind === 'search') {
      searchPanel = panel;
      // Any one of them will do, and the address of a SearXNG is saved even where keys can't be.
      panel.replaceChildren(...(status.storage ? [] : [note(tr('settings.tools.connectElsewhere'))]), ...searchRows(status));
      return;
    }
    if (!status.storage) {
      panel.replaceChildren(note(tr('settings.tools.connectElsewhere')), button(tr('settings.tools.connectHow'), () => shell()?.go('server'), 'settings-ghost'));
      return;
    }
    const row = { brave: braveRow, serpapi: serpapiRow, slack: slackRow }[kind](status);
    panel.replaceChildren(row);
    // Straight to the field: the row's last button is "Add key".
    const buttons = row.querySelectorAll('.cedar-set-integration-side button');
    buttons[buttons.length - 1]?.click();
  }

  async function renderModel(section) {
    modelSection = section;
    section.replaceChildren(note(tr('settings.loading')));
    try { await loadPrefs(); } catch (e) {
      section.replaceChildren(note(tr('settings.loadFailed', { error: e.message }), 'cedar-set-error'));
      return;
    }
    await paintModel(section);
  }

  /** Repaints the Models page after the registry changed, keeping unsaved edits to the defaults. */
  async function refreshModels() {
    if (prefs && modelSection?.isConnected) await paintModel(modelSection);
  }

  /** The Models page from the loaded prefs and `draft`: the models on this server (the registry,
   *  or the list as the picker sees it while it is locked), your defaults, and the system prompt. */
  async function paintModel(section) {
    const defaults = prefs.defaults || null;
    const dirty = () => shell()?.setDirty('model', true);
    const parts = [await registryBlock()];

    const fields = el('div', 'cedar-set-fields');
    // A default model is only chosen while users choose models (Settings -> Advanced).
    if (cedarModels.all().length && cedarModels.selectable()) {
      const modelSelect = el('select');
      const def = cedarModels.byId(cedarModels.defaultId());
      modelSelect.append(new Option(def ? tr('settings.model.cedarDefaultIs', { model: modelLabel(def) }) : tr('settings.model.cedarDefault'), ''));
      for (const m of cedarModels.all()) modelSelect.append(new Option(modelLabel(m), m.id));
      modelSelect.value = cedarModels.byId(draft.model) ? draft.model : '';
      modelSelect.addEventListener('change', () => { draft.model = modelSelect.value || null; dirty(); });
      fields.append(field(tr('settings.model.defaultModel'), modelSelect));
    }
    const turns = el('input');
    turns.type = 'number';
    turns.min = '1';
    turns.max = '1000';
    turns.placeholder = defaults ? tr('settings.model.serverLimitIs', { limit: String(defaults.max_turns_cap) }) : tr('settings.model.serverLimit');
    turns.value = draft.max_turns ?? '';
    turns.addEventListener('input', () => { draft.max_turns = turns.value ? Number(turns.value) : null; dirty(); });
    const turnsField = field(tr('settings.model.maxTurns'), turns);
    turnsField.classList.add('dbg');
    fields.append(turnsField);
    const plan = el('select');
    for (const value of ['auto', 'tool', 'on', 'off']) plan.append(new Option(tr(`settings.plan.${value}`), value));
    plan.value = draft.plan || 'auto';
    plan.addEventListener('change', () => { draft.plan = plan.value; dirty(); });
    fields.append(field(tr('settings.plan.title'), plan));
    // Unset, it is what cedar does (PLAN_CONFIRM).
    const confirm = el('select');
    for (const value of ['auto', 'always']) confirm.append(new Option(tr(`settings.planConfirm.${value}`), value));
    confirm.value = draft.plan_confirm || defaults?.plan_confirm || 'auto';
    confirm.addEventListener('change', () => { draft.plan_confirm = confirm.value; dirty(); });
    fields.append(field(tr('settings.planConfirm.title'), confirm));
    const notes = el('div', 'cedar-set-field-notes');
    notes.append(el('div', 'cedar-set-field-note', tr('settings.plan.note')));
    notes.append(el('div', 'cedar-set-field-note', tr('settings.planConfirm.note')));
    parts.push(block(tr('settings.models.yours'), fields, notes));

    // The system prompt: read as a document, edited as one. Without a saved prompt it shows
    // cedar's default text, which is saved as "unset" so it keeps following cedar's SYSTEM_PROMPT.
    const promptBlock = el('div', 'cedar-set-prompt-block dbg');
    const head = el('div', 'cedar-set-prompt-head');
    const headLeft = el('span');
    const tag = el('span', 'cedar-set-badge', tr('settings.model.cedarDefault'));
    headLeft.append(el('span', 'settings-eyebrow', tr('settings.prompt.title')), tag);
    const acts = el('div', 'cedar-set-prompt-acts');
    head.append(headLeft, acts);
    const reading = el('div', 'cedar-set-prompt');
    const editor = el('textarea', 'cedar-set-prompt-edit');
    editor.setAttribute('aria-label', tr('settings.prompt.title'));
    editor.placeholder = defaults ? '' : tr('settings.prompt.unknownDefault');
    const text = () => draft.system ?? defaultSystem();
    const sync = () => {
      tag.hidden = !isDefaultPrompt();
      reading.textContent = text();
      editor.value = text();
      reading.hidden = editingPrompt;
      editor.hidden = !editingPrompt;
      acts.textContent = '';
      if (editingPrompt) {
        if (!isDefaultPrompt()) acts.append(button(tr('settings.prompt.useDefault'), () => { draft.system = null; editingPrompt = false; sync(); dirty(); }, 'settings-ghost'));
        acts.append(button(tr('settings.prompt.done'), () => { editingPrompt = false; sync(); }, 'settings-ghost'));
      } else {
        acts.append(button(tr('settings.edit'), () => { editingPrompt = true; sync(); editor.focus(); }, 'settings-ghost'));
      }
    };
    editor.addEventListener('input', () => {
      draft.system = editor.value;
      tag.hidden = !isDefaultPrompt();
      dirty();
    });
    sync();
    promptBlock.append(head, reading, editor, el('div', 'cedar-set-field-note', tr('settings.prompt.note')));
    parts.push(promptBlock);
    section.replaceChildren(...parts);
  }

  /**
   * The models on this server. The registry with its form when everyone may manage it
   * (CHAT_MODELS_ACCESS=users) or the Server page is unlocked; otherwise the list as the picker
   * sees it, with where to unlock.
   */
  async function registryBlock() {
    const cfg = deps.config();
    if (modelsOpen() || (cfg.admin_enabled && unlocked())) return modelsSection(null);
    const wrap = el('div', 'cedar-set-models');
    const entries = cedarModels.all();
    wrap.append(cfg.admin_enabled ? note(tr('settings.models.locked')) : shell().ownerNote(tr('settings.models.lockedNoAdmin'), tr('settings.models.lockedNoAdmin.how')));
    if (cedarModels.loaded() && !entries.length) wrap.append(note(tr('settings.model.noneRegistered'), 'cedar-set-error'));
    for (const m of entries) {
      const levels = m.reasoning_levels || [];
      const { row, side } = integrationRow(m.label || m.id, m.model);
      if (m.is_default) side.append(badge(tr('settings.models.default'), 'ok'));
      side.append(badge(levels.length
        ? (m.default_reasoning
          ? tr('settings.models.levelsDefault', { levels: levels.join(', '), level: m.default_reasoning })
          : tr('settings.models.levels', { levels: levels.join(', ') }))
        : tr('settings.models.noLevels')));
      wrap.append(row);
    }
    wrap.append(button(tr('settings.advanced.unlock'), () => shell()?.go('server'), cfg.admin_enabled ? 'primary' : 'settings-ghost'));
    return block(tr('settings.models.server'), wrap);
  }

  const modelLabel = (m) => {
    const name = m.label || m.model || m.id;
    return m.default_reasoning ? `${name} · ${m.default_reasoning}` : name;
  };

  /** PUT the draft; both pages save through this. Resolves when saved, rejects after a toast. */
  async function submit() {
    if (!draft) return;
    const system = (draft.system ?? '').trim();
    const body = {
      tools: draft.tools,
      model: draft.model || null,
      system: isDefaultPrompt() || !system ? null : system,
      max_turns: draft.max_turns ?? null,
      plan: draft.plan || 'auto',
      plan_confirm: draft.plan_confirm || null,
    };
    try {
      const defaults = prefs.defaults;
      prefs = { ...(await deps.api('PUT', '/settings', body)), defaults };
      draft = { tools: prefs.tools, model: prefs.model, system: prefs.system, max_turns: prefs.max_turns, plan: prefs.plan || 'auto', plan_confirm: prefs.plan_confirm };
      toolState = decode(prefs.tools);
      editingPrompt = !isDefaultPrompt();
      updateChip();
      const s = shell();
      s?.setDirty('tools', 0);
      s?.setDirty('model', 0);
      if (toolsSection) renderTools(toolsSection);
      if (modelSection) renderModel(modelSection);
      s?.refresh('tools');
      s?.refresh('model');
    } catch (e) {
      deps.toast(e.message);
      throw e;
    }
  }

  function toolsSummary() {
    if (!prefs || !catalog) return null;
    if (prefs.tools === null || prefs.tools === undefined) return tr('settings.tools.summaryAll');
    const state = decode(prefs.tools);
    const on = [...state.values()].filter((v) => v !== 'none').length;
    return tr('settings.tools.summary', { on, count: state.size });
  }

  function modelSummary() {
    if (!prefs) return null;
    if (cedarModels.loaded() && !cedarModels.all().length) return { text: tr('settings.model.summaryNone'), kind: 'error' };
    const auto = !cedarModels.selectable() && cedarModels.all().length > 1;
    const m = cedarModels.byId(cedarModels.selectable() ? prefs.model : '') || cedarModels.byId(cedarModels.defaultId());
    const parts = [];
    if (auto) parts.push(tr('settings.model.summaryAuto'));
    else if (m) parts.push(m.label || m.model || m.id);
    if (!auto && m?.default_reasoning) parts.push(m.default_reasoning);
    parts.push(prefs.system ? tr('settings.model.customPrompt') : tr('settings.model.defaultPrompt'));
    return parts.join(' · ');
  }

  function field(label, input, extra) {
    const f = el('label', 'cedar-set-field');
    const head = el('span', 'cedar-set-field-head');
    head.append(el('span', '', label));
    if (extra) head.append(extra);
    f.append(head, input);
    return f;
  }

  // -- Settings: integrations (admin) ------------------------------------------------------------

  const unlocked = () => Boolean(adminToken() || memoryAdmin);

  /** Whether the server lets everyone with the access token manage the models (CHAT_MODELS_ACCESS=users). */
  const modelsOpen = () => deps.config().models_access === 'users';

  function block(title, ...children) {
    const b = el('div', 'cedar-set-block');
    const head = el('div', 'cedar-set-block-head');
    head.append(el('span', 'settings-eyebrow', title));
    b.append(head, ...children);
    return b;
  }

  /** The registry and the form that adds one, as a block of the Models page. `status` is the
   *  integrations status when the Server page is unlocked; without it the list's own `storage` is used. */
  async function modelsSection(status) {
    const models = await modelsBlock(status);
    const b = block(tr('settings.models.server'), models.wrap);
    b.querySelector('.cedar-set-block-head').append(models.add);
    return b;
  }

  /** The Server page while the admin token isn't there: how to turn it on (no CHAT_ADMIN_TOKEN)
   *  or the unlock form. */
  async function lockedView(section, error) {
    const cfg = deps.config();
    const parts = [];
    if (!cfg.admin_enabled) {
      try { await loadCatalog(); } catch { /* the help is shown without the list */ }
      const card = el('div', 'cedar-set-unlock-card');
      card.append(setupHelp());
      parts.push(card);
    } else {
      parts.push(unlockForm(error));
    }
    section.replaceChildren(...parts);
  }

  async function renderIntegrations(section = integrationsSection) {
    if (!section) return;
    integrationsSection = section;
    const cfg = deps.config();
    shell()?.refresh('server');
    if (!cfg.admin_enabled || !unlocked()) {
      await lockedView(section);
      return;
    }
    section.replaceChildren(note(tr('settings.loading')));
    let status;
    try {
      status = await adminApi('GET', '/integrations');
    } catch (e) {
      if (e.status === 403) {
        setAdminToken('');
        shell()?.refresh('server');
        await lockedView(section, e.message);
      } else {
        section.replaceChildren(note(e.message, 'cedar-set-error'));
      }
      return;
    }
    const parts = [];
    if (!status.storage) {
      parts.push(note(tr('settings.server.noStorage')));
    }
    parts.push(block(tr('settings.search.block'), note(tr('settings.search.intro')), ...searchRows(status)), block('Best Buy', bestbuyRow(status)), block('SerpApi', serpapiRow(status)), block('Slack', slackRow(status)), block(tr('settings.server.attachments'), await imageSizeRow()), block(tr('settings.server.sandbox'), await sandboxIdleRow()));
    const tools = await personalToolsBlock();
    if (tools) parts.push(block(tr('settings.server.personalTools'), tools));
    const market = await marketplaceBlock();
    if (market) parts.push(block(tr('settings.server.communityTools'), market));
    section.replaceChildren(...parts);
  }

  // -- Settings: MCP servers, the connections built into Cedar (admin) -----------------------------

  let connectionsEl = null;
  let connectionWanted = null;

  /** Google and the Slack app for people's own accounts, which cedar reaches through their MCP
   *  servers with sign-ins of its own: drawn at the top of the MCP servers page (mcp.js), into
   *  `target`. */
  async function renderConnections(target = connectionsEl) {
    if (!target) return;
    connectionsEl = target;
    let status;
    try {
      status = await adminApi('GET', '/integrations');
    } catch (e) {
      target.replaceChildren(note(e.message, 'cedar-set-error'));
      return;
    }
    const rows = [googleConnection(status), slackClientRow(status)];
    target.replaceChildren(block(tr('mcp.builtIn'), ...(status.storage ? [] : [note(tr('settings.server.noStorage'))]), ...rows));
    showConnection();
  }

  /** Open the MCP servers page at a connection, 'google' or 'slack': now, or once it is drawn. */
  function openConnection(connection) {
    connectionWanted = connection;
    shell()?.go('mcp');
    showConnection();
  }

  function showConnection() {
    const row = connectionWanted && connectionsEl?.querySelector(`[data-connection="${connectionWanted}"]`);
    if (!row) return;
    connectionWanted = null;
    row.scrollIntoView({ block: 'center' });
    row.querySelector('.cedar-set-integration-side button')?.focus({ preventScroll: true });
  }

  /** What is needed once, folded under `summary`. */
  function folded(summary, ...nodes) {
    const details = el('details', 'cedar-set-fold');
    details.append(el('summary', '', summary), ...nodes);
    return details;
  }

  /** Google in one row: its OAuth client until there is one, then the account, with the client
   *  folded under it. */
  function googleConnection(status) {
    const g = status.google || {};
    const account = g.enabled && (g.client?.configured || g.source === 'env');
    const row = account ? googleRow(status) : googleClientRow(status);
    row.dataset.connection = 'google';
    if (account && g.client?.configured) row.querySelector('.cedar-set-integration-main').append(folded(tr('settings.googleClient.title'), googleClientRow(status)));
    if (g.configured || g.accounts?.length) {
      const before = JSON.stringify(g.accounts);
      const more = moreGoogle(g, {
        client: g.client?.configured,
        connect: async (body) => {
          if (await goSignIn((q) => adminApi('POST', `/integrations/google/accounts/connect${q}`, body))) {
            awaitBrowserSignIn((now) => JSON.stringify(now.accounts) !== before);
          }
        },
        remove: async (id) => {
          await adminApi('DELETE', `/integrations/google/accounts/${encodeURIComponent(id)}`);
          renderConnections();
          refreshTools();
        },
      });
      if (more) row.append(more);
    }
    return row;
  }

  // -- Settings: advanced (admin) ----------------------------------------------------------------

  let advancedSection = null;
  /** cedar's server settings as last loaded for the Advanced page, for its nav line. */
  let advancedSettings = null;

  /** Whether models are chosen by hand, open to whoever may manage the models; then the server-wide options most
   *  setups leave alone, which need the admin token: how long a run may take, and what runs the
   *  sandboxes. */
  async function renderAdvanced(section = advancedSection) {
    if (!section) return;
    advancedSection = section;
    const expert = [advancedBlock(tr('settings.advanced.models'), modelSelectionRow())];
    const cfg = deps.config();
    if (!cfg.admin_enabled || !unlocked()) {
      advancedSettings = null;
      const card = el('div', 'cedar-set-help');
      card.append(cfg.admin_enabled ? note(tr('settings.advanced.locked')) : shell().ownerNote(tr('settings.advanced.noAdmin'), tr('settings.advanced.noAdmin.how')));
      if (cfg.admin_enabled) card.append(button(tr('settings.advanced.unlock'), () => shell()?.go('server'), 'primary'));
      section.replaceChildren(...expert, sandboxBlock(card));
      shell()?.refresh('advanced');
      return;
    }
    section.replaceChildren(...expert, note(tr('settings.loading')));
    try {
      advancedSettings = await adminApi('GET', '/integrations/settings');
    } catch (e) {
      advancedSettings = null;
      if (e.status === 403) {
        // A wrong token: the Server page asks for it again.
        setAdminToken('');
        return renderAdvanced(section);
      }
      section.replaceChildren(...expert, sandboxBlock(note(e.message, 'cedar-set-error')));
      shell()?.refresh('advanced');
      return;
    }
    const runs = advancedBlock(tr('settings.advanced.runs'), await runTimeoutRow(advancedSettings));
    // Only where the server offers the `computer` tool at all (COMPUTER=on).
    const computer = advancedSettings.computer_enabled
      ? [advancedBlock(tr('settings.advanced.computer'), computerRow(advancedSettings))]
      : [];
    section.replaceChildren(...expert, runs, sandboxBlock(openShellRow(advancedSettings)), ...computer);
    shell()?.refresh('advanced');
  }

  /** A block of the Advanced page: an eyebrow `title` over `content`. */
  function advancedBlock(title, content) {
    const b = el('div', 'cedar-set-block');
    const head = el('div', 'cedar-set-block-head');
    head.append(el('span', 'settings-eyebrow', title));
    b.append(head, content);
    return b;
  }

  /** The switch that brings the model pickers back (cedar's `model_selection` setting). Off, the
   *  default, cedar chooses the model of every message by the models' sizes. Whoever may manage
   *  the models may flip it. */
  function modelSelectionRow() {
    const cfg = deps.config();
    const allowed = modelsOpen() || (cfg.admin_enabled && unlocked());
    const { row, main, side } = integrationRow(tr('settings.advanced.modelSelection.title'), tr('settings.advanced.modelSelection.desc'));
    const sw = el('button', 'cedar-set-switch');
    sw.type = 'button';
    sw.setAttribute('role', 'switch');
    sw.setAttribute('aria-label', tr('settings.advanced.modelSelection.title'));
    sw.disabled = !allowed;
    const state = badge('', 'ok');
    const problem = el('small', 'cedar-set-error');
    problem.hidden = true;
    if (!allowed) {
      row.classList.add('unavailable');
      sw.title = tr('settings.advanced.modelSelection.locked');
    }
    main.append(problem);
    const show = (on) => {
      sw.setAttribute('aria-checked', String(on));
      state.textContent = tr(on ? 'settings.advanced.modelSelection.manual' : 'settings.advanced.modelSelection.auto');
    };
    show(cedarModels.selectable());
    sw.addEventListener('click', async () => {
      const was = sw.getAttribute('aria-checked') === 'true';
      sw.disabled = true;
      problem.hidden = true;
      try {
        const saved = await adminApi('PUT', '/integrations/model-selection', { enabled: !was });
        const now = saved?.selection === true;
        show(now);
        // The pickers in the composer and the agent form follow, and the Models page's default.
        await modelsChanged();
        refreshModels();
        deps.toast(tr(now ? 'settings.advanced.modelSelection.savedOn' : 'settings.advanced.modelSelection.savedOff'));
      } catch (err) {
        show(was);
        problem.textContent = err.message;
        problem.hidden = false;
      } finally {
        sw.disabled = !allowed;
        shell()?.refresh('model');
      }
    });
    side.append(state, sw);
    return row;
  }

  /** The Advanced page's Sandbox block around `content`. */
  function sandboxBlock(content) {
    return advancedBlock(tr('settings.server.sandbox'), content);
  }

  /** `secs` as people say it: whole hours or minutes when it is that, else seconds. */
  function duration(secs) {
    if (secs % 3600 === 0) return tr('settings.runTimeout.hours', { count: secs / 3600 });
    if (secs % 60 === 0) return tr('settings.idle.minutes', { count: secs / 60 });
    return tr('settings.runTimeout.seconds', { count: secs });
  }

  /** How long a run may take before cedar stops it (`run_timeout_secs`; empty is RUN_TIMEOUT_SECS). */
  function runTimeoutRow(settings) {
    return serverSettingRow({
      title: tr('settings.runTimeout.title'),
      desc: tr('settings.runTimeout.desc'),
      key: 'run_timeout_secs',
      unit: 's',
      label: tr('settings.runTimeout.label'),
      range: (d) => [d.min_run_timeout_secs ?? 60, d.max_run_timeout_secs ?? 86400],
      fallback: 600,
      shown: duration,
      saved: (n) => tr('settings.runTimeout.saved', { duration: duration(n) }),
      settings,
      after: () => renderAdvanced(),
    });
  }

  /** The switch between Docker (off, the default) and OpenShell (on) for conversations' sandboxes. */
  function openShellRow(settings) {
    // With encryption on, sandboxes run on Docker: only there are workspaces kept encrypted.
    const encrypted = settings.openshell_blocked_by_encryption === true;
    const supported = settings.openshell_supported !== false && !encrypted;
    const on = settings.sandbox_runtime === 'openshell' && !encrypted;
    const { row, main, side } = integrationRow(tr('settings.advanced.openshell.title'), tr('settings.advanced.openshell.desc'));
    const sw = el('button', 'cedar-set-switch');
    sw.type = 'button';
    sw.setAttribute('role', 'switch');
    sw.setAttribute('aria-checked', String(on));
    sw.setAttribute('aria-label', tr('settings.advanced.openshell.title'));
    sw.disabled = !supported;
    const state = badge(on ? 'OpenShell' : 'Docker', 'ok');
    const problem = el('small', 'cedar-set-error');
    problem.hidden = true;
    if (encrypted) {
      // Greyed out, with the reason in view and a way to the setting that causes it.
      row.classList.add('unavailable');
      sw.title = tr('settings.advanced.openshell.encrypted');
      const open = el('div');
      open.append(button(tr('settings.advanced.openshell.encryptionOpen'), () => shell()?.go('security'), 'settings-ghost'));
      main.append(el('small', 'cedar-set-hint', tr('settings.advanced.openshell.encrypted')), open);
    } else if (!supported) {
      // Greyed out: OpenShell has no Windows release, so there is nothing to switch to.
      row.classList.add('unavailable');
      sw.title = tr('settings.advanced.openshell.unsupported');
    }
    main.append(problem);
    // Nothing to install while encryption keeps sandboxes on Docker.
    if (!encrypted) row.append(installSteps(settings.server_os || '', supported && !on));
    const show = (now) => {
      sw.setAttribute('aria-checked', String(now));
      state.textContent = now ? 'OpenShell' : 'Docker';
    };
    sw.addEventListener('click', async () => {
      const was = sw.getAttribute('aria-checked') === 'true';
      sw.disabled = true;
      problem.hidden = true;
      state.textContent = tr('settings.advanced.openshell.checking');
      try {
        advancedSettings = await adminApi('PUT', '/integrations/settings', { sandbox_runtime: was ? null : 'openshell' });
        const now = advancedSettings.sandbox_runtime === 'openshell';
        show(now);
        deps.toast(tr(now ? 'settings.advanced.openshell.savedOn' : 'settings.advanced.openshell.savedOff'));
      } catch (err) {
        show(was);
        problem.textContent = err.message;
        problem.hidden = false;
      } finally {
        sw.disabled = !supported;
        shell()?.refresh('advanced');
      }
    });
    side.append(state, sw);
    return row;
  }

  /**
   * What the `computer` tool works (`computer_runtime`): a desktop in a container (off), or the
   * computer cedar's server runs on (on). Unset is the server's COMPUTER_RUNTIME.
   */
  function computerRow(settings) {
    const native = (s) => (s.computer_runtime ?? s.defaults?.computer_runtime) === 'native';
    const supported = settings.native_computer_supported !== false;
    const on = native(settings);
    const { row, main, side } = integrationRow(tr('settings.advanced.computer.title'), tr('settings.advanced.computer.desc'));
    const sw = el('button', 'cedar-set-switch');
    sw.type = 'button';
    sw.setAttribute('role', 'switch');
    sw.setAttribute('aria-checked', String(on));
    sw.setAttribute('aria-label', tr('settings.advanced.computer.title'));
    // A server that can't drive its own computer has nothing to switch to; one already set to it
    // can still be switched back.
    const usable = supported || on;
    sw.disabled = !usable;
    const label = (now) => tr(now ? 'settings.advanced.computer.stateNative' : 'settings.advanced.computer.stateDocker');
    const state = badge(label(on), 'ok');
    const problem = el('small', 'cedar-set-error');
    problem.hidden = true;
    if (!usable) {
      row.classList.add('unavailable');
      sw.title = tr('settings.advanced.computer.unsupported');
    }
    main.append(problem);
    const show = (now) => {
      sw.setAttribute('aria-checked', String(now));
      state.textContent = label(now);
    };
    sw.addEventListener('click', async () => {
      const was = sw.getAttribute('aria-checked') === 'true';
      // Handing over the real computer is worth a second look; going back to the sandbox is not.
      if (!was && !(await cedarConfirm(tr('settings.advanced.computer.confirm'), { ok: tr('settings.allow') }))) return;
      sw.disabled = true;
      problem.hidden = true;
      state.textContent = tr('settings.advanced.openshell.checking');
      try {
        advancedSettings = await adminApi('PUT', '/integrations/settings', { computer_runtime: was ? 'docker' : 'native' });
        const now = native(advancedSettings);
        show(now);
        deps.toast(tr(now ? 'settings.advanced.computer.savedOn' : 'settings.advanced.computer.savedOff'));
      } catch (err) {
        show(was);
        problem.textContent = err.message;
        problem.hidden = false;
      } finally {
        sw.disabled = !(supported || sw.getAttribute('aria-checked') === 'true');
        shell()?.refresh('advanced');
      }
    });
    side.append(state, sw);
    return row;
  }

  /** The commands that set OpenShell up for cedar, for the OS cedar runs on (not the browser's). */
  const OPENSHELL_INSTALL = 'curl -LsSf https://raw.githubusercontent.com/NVIDIA/OpenShell/main/install.sh | sh';
  // Each block is pasted into a terminal as it is (zsh on a Mac), so: no shell comments, which
  // interactive zsh runs as commands, and the TOML only inside a heredoc. A config file that has
  // the section already is left alone, since a second one would stop the gateway from starting.
  // The file needs `[openshell]` and `version = 2` on top, or the gateway refuses all of it: an
  // empty file (or none) gets them first.
  const openShellConfig = (pick, settings) => [
    ...pick,
    'mkdir -p "$(dirname "$F")"',
    'if ! grep -qs \'^\\[openshell\\]\' "$F"; then',
    '  { printf \'[openshell]\\nversion = 2\\n\'; [ ! -f "$F" ] || cat "$F"; } > "$F.new" && mv "$F.new" "$F"',
    'fi',
    'if grep -qs \'^\\[openshell\\.drivers\\.docker\\]\' "$F"; then',
    '  echo "$F already has [openshell.drivers.docker]; make sure it sets: ' + settings.join(', ').replace(/"/g, '\\"') + '"',
    'else',
    '  cat >> "$F" <<\'EOF\'',
    '',
    '[openshell.drivers.docker]',
    ...settings,
    'EOF',
    'fi',
  ].join('\n');
  const OPENSHELL_STEPS = {
    macos: {
      name: 'macOS',
      // Docker Desktop has no host networking unless it is turned on in its settings.
      // Homebrew's service reads ~/.config/openshell/gateway.toml when there is one, and its own
      // file under the Homebrew prefix only otherwise.
      config: openShellConfig([
        'F="${XDG_CONFIG_HOME:-$HOME/.config}/openshell/gateway.toml"',
        '[ -f "$F" ] || F="$(brew --prefix)/var/openshell/gateway.toml"',
      ], ['allow_driver_config = true', 'supervisor_network_mode = "bridge"']),
      // The gateway takes a few seconds to listen after a restart.
      restart: 'brew services restart nvidia/openshell/openshell\nsleep 5\nopenshell status',
    },
    linux: {
      name: 'Linux',
      // As the user cedar runs as; the file needs its header if the installer made none.
      config: openShellConfig([
        'F="${XDG_CONFIG_HOME:-$HOME/.config}/openshell/gateway.toml"',
      ], ['allow_driver_config = true']),
      restart: 'systemctl --user restart openshell-gateway\nsleep 5\nopenshell status',
    },
  };
  const OPENSHELL_GUIDE = 'https://github.com/hanneshapke/cedar#openshell-sandboxes-opt-in';

  /** A command to copy, with a Copy button. */
  function codeBlock(text) {
    const wrap = el('div', 'cedar-set-install-code');
    const pre = el('pre');
    pre.append(el('code', '', text));
    const copy = button(tr('settings.advanced.install.copy'), async () => {
      try {
        await navigator.clipboard.writeText(text);
        copy.textContent = tr('settings.advanced.install.copied');
      } catch { /* not over plain HTTP from another machine; the text can still be selected */ }
    });
    wrap.append(pre, copy);
    return wrap;
  }

  /** "How to install OpenShell", under the switch: the steps for the server's OS (open while
   *  OpenShell is off), or why there are none on Windows. */
  function installSteps(os, open) {
    const steps = OPENSHELL_STEPS[os];
    const box = el('details', 'cedar-set-install');
    // Open while there is something to do: OpenShell is off, or (on Windows) to say why not.
    box.open = steps ? open : true;
    box.append(el('summary', '', steps ? tr('settings.advanced.install.title', { os: steps.name }) : tr('settings.advanced.install.titleAny')));
    if (!steps) {
      box.append(el('p', '', os === 'windows' ? tr('settings.advanced.install.windows') : tr('settings.advanced.install.other')));
      return box;
    }
    const list = el('ol');
    const step = (text, code) => {
      const li = el('li');
      li.append(el('p', '', text));
      if (code) li.append(codeBlock(code));
      list.append(li);
    };
    step(tr('settings.advanced.install.get'), OPENSHELL_INSTALL);
    step(tr('settings.advanced.install.config'), steps.config);
    step(tr('settings.advanced.install.restart'), steps.restart);
    const last = el('li');
    const p = el('p', '', `${tr('settings.advanced.install.done')} `);
    const link = el('a', '', tr('settings.advanced.install.guide'));
    link.href = OPENSHELL_GUIDE;
    link.target = '_blank';
    link.rel = 'noopener';
    p.append(link);
    last.append(p);
    list.append(last);
    box.append(list);
    return box;
  }

  /** The Advanced page's nav line: the sandbox runtime, once known. */
  function advancedSummary() {
    if (!deps?.config()?.admin_enabled || !unlocked()) return tr('shell.tag.ADMIN');
    if (advancedSettings) return advancedSettings.sandbox_runtime === 'openshell' ? 'OpenShell' : 'Docker';
    return null;
  }

  /** Expert mode (trace-view.js): for this browser only, so a page of its own that anyone changes. */
  function renderExpert(section) {
    section.replaceChildren(cedarTrace.settingsBlock());
  }

  /** Forget the admin token: the pages it opened are drawn as anyone sees them. */
  function lock() {
    setAdminToken('');
    renderIntegrations();
    renderAdvanced();
    refreshModels();
    shell()?.refresh('server');
  }

  /** The page head's Lock button, when the admin token is in. */
  function serverActions() {
    if (!deps?.config()?.admin_enabled || !unlocked()) return null;
    return [button(tr('settings.server.lock'), lock, 'settings-ghost')];
  }

  /** Where keys go when this page can't manage them (no CHAT_ADMIN_TOKEN). */
  function setupHelp() {
    const wrap = el('div', 'cedar-set-help');
    wrap.append(note(tr('settings.setup.intro')));
    const list = el('ul');
    const item = (code, text) => {
      const li = el('li');
      li.append(el('code', '', code), ` ${text}`);
      list.append(li);
    };
    item('CHAT_ADMIN_TOKEN', tr('settings.setup.adminToken'));
    item('CEDAR_SECRET_KEY', tr('settings.setup.secretKey'));
    item('CEDAR_ADMIN_KEYS', tr('settings.setup.adminKeys'));
    wrap.append(list);
    wrap.append(note(tr('settings.setup.where')));
    const missing = groups().filter((g) => !g.available);
    if (missing.length) {
      const l = el('ul');
      for (const g of missing) {
        const li = el('li');
        li.append(el('strong', '', g.label), `: ${g.reason || tr('settings.setup.notOffered')}`);
        l.append(li);
      }
      wrap.append(note(tr('settings.setup.unavailable')), l);
    }
    return wrap;
  }

  function unlockForm(error) {
    const form = el('form', 'cedar-set-unlock');
    const input = el('input');
    input.type = 'password';
    input.autocomplete = 'off';
    input.placeholder = tr('settings.unlock.token');
    input.setAttribute('aria-label', tr('settings.unlock.token'));
    form.append(input, button(tr('settings.unlock.button'), () => form.requestSubmit(), 'primary'));
    form.addEventListener('submit', (e) => {
      e.preventDefault();
      if (!input.value.trim()) return;
      setAdminToken(input.value.trim());
      renderIntegrations();
      renderAdvanced();
      refreshModels();
      refreshTools();
    });
    const wrap = el('div', 'cedar-set-unlock-card');
    wrap.append(note(tr('settings.unlock.intro')));
    if (error) wrap.append(note(error, 'cedar-set-error'));
    wrap.append(form);
    return wrap;
  }

  function badge(text, kind = '') {
    return el('span', `cedar-set-badge ${kind}`, text);
  }

  function integrationRow(title, description) {
    const row = el('div', 'cedar-set-integration');
    const main = el('div', 'cedar-set-integration-main');
    main.append(el('strong', '', title), el('small', '', description));
    const side = el('div', 'cedar-set-integration-side');
    row.append(main, side);
    return { row, main, side };
  }

  // -- the model registry --------------------------------------------------------------------------

  /** Tell the apps the registry changed, so their pickers follow. */
  async function modelsChanged() {
    try { await cedarModels.load(deps.api); } catch { /* the next load retries */ }
    document.dispatchEvent(new CustomEvent('cedar-models-changed'));
  }

  /**
   * The models cedar has registered, each with its server, and a form to add one. Every entry can
   * be edited, made the default, or removed; the first one registered is the default.
   */
  async function modelsBlock(status) {
    const wrap = el('div', 'cedar-set-models');
    let entries;
    let storage;
    try {
      ({ models: entries, storage } = await adminApi('GET', '/integrations/models'));
    } catch (e) {
      wrap.append(note(tr('settings.models.listFailed', { error: e.message }), 'cedar-set-error'));
      return { wrap, add: el('span') };
    }
    entries = entries || [];
    status = status || { storage: Boolean(storage) };
    // The button sits in the block's heading, so it is in view however long the list is. The form
    // it opens goes right under the intro, above the first entry.
    const intro = entries.length
      ? note(tr('settings.models.intro'))
      : note(tr('settings.models.introEmpty'), 'cedar-set-error');
    wrap.append(intro);
    const add = button(tr('settings.models.add'), async () => {
      add.hidden = true;
      const chooser = await modelChooser(status, entries, () => { add.hidden = false; chooser.remove(); });
      intro.after(chooser);
      chooser.querySelector('.cedar-set-choice:not(:disabled)')?.focus();
    }, entries.length ? 'settings-ghost' : 'primary');
    add.setAttribute('aria-label', tr('settings.models.add'));
    for (const entry of entries) wrap.append(modelRow(entry, status));
    return { wrap, add };
  }

  // -- adding a model: three ways, as on the desktop app's setup page ---------------------------------

  /** Where the desktop app's window is sent for its setup page with the llama.cpp option open. */
  const SETUP_MODEL_PATH = '/__cedar-app/setup/model';
  /** The registry entry of the model the desktop app runs with llama.cpp. */
  const LLAMA_ID = 'llama';

  function inDesktopApp() {
    return window.__CEDAR_DESKTOP_APP__ === true;
  }

  /**
   * The hosted providers and the presets of model servers people run themselves
   * (/model-servers.json, which the desktop app's setup page uses too). Without it the forms
   * still take an address.
   */
  let modelServersLoad = null;
  function modelServers() {
    const json = (path) => fetch(path).then((r) => (r.ok ? r.json() : Promise.reject(new Error(String(r.status)))));
    // Each provider also gets the names to look for when suggesting one of its models
    // (/suggested-models.json: its own, then the default ones).
    modelServersLoad ??= Promise.all([json('/model-servers.json'), json('/suggested-models.json').catch(() => ({}))])
      .then(([servers, suggested]) => ({
        ...servers,
        providers: servers.providers.map((p) => ({ ...p, suggested: [...((suggested.providers || {})[p.name] || []), ...(suggested.default || [])] })),
        // The sets the reasoning-levels dropdown offers, and which of them a model takes.
        reasoning: { presets: suggested.reasoning?.presets || [], models: suggested.reasoning?.models || [] },
        // Which models read images, by name.
        images: suggested.images || [],
      }))
      .catch(() => { modelServersLoad = null; return { providers: [], presets: [] }; });
    return modelServersLoad;
  }

  /**
   * Whether a model can be run here with llama.cpp, and if not, why. Only the desktop app does
   * that, and it says what it can do in `window.__CEDAR_LLAMA__` (state: available, installed,
   * no_gpu or remote). One model is all it runs: the GPU's memory holds one, so while there is
   * one (the app says so, or its entry is in the registry) another cannot be added.
   */
  function llamaOption(entries) {
    if (!inDesktopApp()) return { text: tr('settings.add.llamaNotApp') };
    const app = window.__CEDAR_LLAMA__ || {};
    const entry = entries.find((e) => e.id === LLAMA_ID);
    if (entry || app.state === 'installed') {
      return { text: tr('settings.add.llamaInstalled', { model: app.model || entry?.label || entry?.model || 'llama.cpp' }) };
    }
    if (app.state === 'remote') return { text: tr('settings.add.llamaRemote') };
    if (app.state === 'no_gpu') return { text: tr('settings.add.llamaNoGpu') };
    return {
      available: true,
      text: app.model ? tr('settings.add.llamaText', { model: app.model }) : tr('settings.add.llamaTextAny'),
    };
  }

  /**
   * What "Add a model" opens: run one here with llama.cpp (the desktop app does that, on its
   * setup page), use a hosted provider, or use a model server that already runs. The last two
   * open the form under the options. `onDone` closes it all.
   */
  async function modelChooser(status, entries, onDone) {
    const servers = await modelServers();
    const wrap = el('div', 'cedar-set-add');
    const cards = el('div', 'cedar-set-choices');
    const cancel = button(tr('settings.cancel'), onDone);
    let form = null;
    const card = (title, text, onClick) => {
      const b = el('button', 'cedar-set-choice');
      b.type = 'button';
      b.append(el('strong', '', title), el('span', '', text));
      b.addEventListener('click', () => onClick(b));
      cards.append(b);
      return b;
    };
    const open = (kind) => (b) => {
      form?.remove();
      cancel.remove();
      for (const other of cards.children) other.classList.toggle('open', other === b);
      form = modelForm(null, status, onDone, { kind, servers });
      wrap.append(form);
      form.querySelector('select, input:not([hidden])')?.focus();
    };
    const llama = llamaOption(entries);
    const llamaCard = card(tr('settings.add.llama'), llama.text, () => cedarAskApp(SETUP_MODEL_PATH));
    llamaCard.disabled = !llama.available;
    card(tr('settings.add.hosted'), tr('settings.add.hostedText'), open('hosted'));
    card(tr('settings.add.own'), tr('settings.add.ownText'), open('own'));
    wrap.append(cards, cancel);
    return wrap;
  }

  /**
   * The reply limit as a slider over the usual sizes, up to `most` (a saved limit that is none
   * of them gets a stop of its own). `value()` is the number it stands at.
   */
  function tokenLimitField(saved, most = Infinity) {
    const stops = [...new Set([1024, 2048, 4096, 8192, 16384, 32768, 65536, 131072].filter((n) => n <= most).concat(saved))].sort((x, y) => x - y);
    const slider = el('input', 'cedar-set-range');
    slider.type = 'range';
    slider.min = '0';
    slider.max = String(stops.length - 1);
    slider.step = '1';
    slider.value = String(stops.indexOf(saved));
    slider.setAttribute('aria-label', tr('settings.form.maxTokens'));
    const shown = el('span', 'cedar-set-range-value');
    const value = () => stops[Number(slider.value)];
    const show = () => {
      shown.textContent = value().toLocaleString(document.documentElement.lang || undefined);
      slider.setAttribute('aria-valuetext', shown.textContent);
    };
    slider.addEventListener('input', show);
    show();
    const field = el('label', 'cedar-set-field');
    const head = el('span', 'cedar-set-field-head');
    head.append(el('span', '', tr('settings.form.maxTokens')), shown);
    field.append(head, slider, el('small', 'cedar-set-field-note', tr('settings.form.maxTokensNote')));
    return { field, slider, value };
  }

  /**
   * The reply limit of the model the desktop app runs with llama.cpp. The app owns the rest of
   * that entry, so this is all of it that Settings changes; the app keeps what is saved here.
   */
  function replyLimitForm(entry, onDone) {
    const form = el('form', 'cedar-set-inline cedar-set-endpoint');
    const number = (n) => n.toLocaleString(document.documentElement.lang || undefined);
    const { field, value } = tokenLimitField(entry.max_tokens ?? DEFAULT_MAX_TOKENS, LLAMA_CONTEXT);
    field.append(el('small', 'cedar-set-field-note', tr('settings.form.maxTokensLlama', { tokens: number(LLAMA_CONTEXT), seconds: REPLY_SECONDS })));
    const saveBtn = button(tr('settings.save'), () => form.requestSubmit(), 'primary');
    form.append(field, saveBtn, button(tr('settings.cancel'), onDone));
    form.addEventListener('submit', async (e) => {
      e.preventDefault();
      saveBtn.disabled = true;
      try {
        // Only the limit: what the body leaves out, cedar keeps.
        const saved = await adminApi('PUT', `/integrations/models/${encodeURIComponent(entry.id)}`, { base_url: entry.base_url, model: entry.model, max_tokens: value() });
        deps.toast(tr('settings.models.replyLimitSaved', { name: saved.label || saved.id, tokens: number(saved.max_tokens) }));
        await modelsChanged();
        refreshModels();
      } catch (err) {
        saveBtn.disabled = false;
        deps.toast(err.message);
      }
    });
    return form;
  }

  /**
   * What the model's server says about itself, as a line in its row: whether it is writing, how
   * fast it writes and how much that makes in the time a reply may take, and what it has done
   * since it started. Only llama.cpp started with `--metrics` says (Cedar's own always is); the
   * line stays away for any other server. It is read again while the page is open.
   */
  function modelStats(entry, main) {
    const line = el('small', 'cedar-set-stats');
    line.hidden = true;
    main.append(line);
    const lang = document.documentElement.lang || undefined;
    const whole = (n) => Math.round(n).toLocaleString(lang);
    const show = (stats) => {
      line.hidden = !stats?.available;
      if (line.hidden) return;
      const parts = [tr(stats.requests_processing ? 'settings.stats.busy' : 'settings.stats.idle')];
      const speed = stats.generation_tokens_per_second;
      if (speed > 0) {
        const perSecond = (n) => n.toLocaleString(lang, { maximumFractionDigits: n < 100 ? 1 : 0 });
        parts.push(tr('settings.stats.speed', { speed: perSecond(speed), tokens: whole(speed * REPLY_SECONDS), seconds: REPLY_SECONDS }));
        if (stats.prompt_tokens_per_second > 0) parts.push(tr('settings.stats.reads', { speed: perSecond(stats.prompt_tokens_per_second) }));
        if (stats.generated_tokens > 0) parts.push(tr('settings.stats.written', { tokens: whole(stats.generated_tokens) }));
        if (stats.max_context_tokens > 0) parts.push(tr('settings.stats.context', { tokens: whole(stats.max_context_tokens) }));
      } else {
        parts.push(tr('settings.stats.none'));
      }
      line.textContent = parts.join(' · ');
    };
    const load = async () => {
      try { show(await adminApi('GET', `/integrations/models/${encodeURIComponent(entry.id)}/stats`)); } catch { line.hidden = true; }
    };
    load().then(() => {
      // A server that has no numbers is not asked again.
      if (line.hidden) return;
      const timer = setInterval(() => {
        if (!line.isConnected) clearInterval(timer);
        else if (!document.hidden) load();
      }, STATS_EVERY_MS);
    });
  }

  function modelRow(entry, status) {
    const levels = entry.reasoning_levels || [];
    const { row, main, side } = integrationRow(entry.label || entry.id, tr('settings.models.at', { model: entry.model, url: entry.base_url }));
    // Where it runs and what it is called there: for expert mode. Everyone else reads its name.
    main.querySelector('small').classList.add('dbg');
    main.append(el('small', 'dbg', tr('settings.models.id', { id: entry.id })));
    // The model the desktop app runs with llama.cpp is the app's to change and remove: taken out
    // of the registry alone, its server would keep running and the entry come back.
    const runByApp = entry.id === LLAMA_ID && inDesktopApp();
    if (runByApp) side.append(badge(tr('settings.models.runByCedar')));
    if (entry.is_default) side.append(badge(tr('settings.models.default'), 'ok'));
    if (entry.api_key_set) side.append(badge(tr('settings.models.keySet')));
    if (entry.multimodal) side.append(badge(tr('settings.models.images')));
    if (entry.video) side.append(badge(tr('settings.models.video')));
    side.append(badge(levels.length
      ? (entry.default_reasoning
        ? tr('settings.models.levelsDefault', { levels: levels.join(', '), level: entry.default_reasoning })
        : tr('settings.models.levels', { levels: levels.join(', ') }))
      : tr('settings.models.noLevels'), 'dbg'));
    if (entry.max_tokens) side.append(badge(tr('settings.models.maxTokensBadge', { count: entry.max_tokens }), 'dbg'));
    // What the server listed when the entry was checked is offered in the edit form; the row only
    // says when the model name is not one of them.
    if (Array.isArray(entry.listed_models) && !entry.listed_models.includes(entry.model)) {
      const listed = entry.listed_models.length ? entry.listed_models.join(', ') : tr('settings.models.listedNone');
      main.append(el('small', 'cedar-set-warn-text', tr('settings.models.notListed', { model: entry.model, listed })));
    }
    modelStats(entry, main);
    let form = null;
    if (runByApp) {
      side.append(button(tr('settings.models.replyLimit'), () => {
        if (form) { form.remove(); form = null; return; }
        form = replyLimitForm(entry, () => { form?.remove(); form = null; });
        row.append(form);
        form.querySelector('input').focus();
      }));
      side.append(button(tr('settings.models.manage'), () => cedarAskApp(SETUP_MODEL_PATH)));
    } else {
      side.append(button(tr('settings.edit'), async () => {
        if (form) { form.remove(); form = null; return; }
        // The lists hold the reasoning-level sets the form's dropdown offers.
        const servers = await modelServers();
        if (form) return;
        form = modelForm(entry, status, () => { form?.remove(); form = null; }, { servers });
        row.append(form);
        form.querySelector('input').focus();
      }));
    }
    if (!entry.is_default) {
      side.append(button(tr('settings.models.makeDefault'), async () => {
        try {
          await adminApi('PUT', `/integrations/models/${encodeURIComponent(entry.id)}`, { base_url: entry.base_url, model: entry.model, is_default: true });
          deps.toast(tr('settings.models.isDefault', { name: entry.label || entry.id }));
          await modelsChanged();
          refreshModels();
        } catch (err) { deps.toast(err.message); }
      }));
    }
    if (!runByApp) side.append(button(tr('settings.remove'), async () => {
      if (!(await cedarConfirm(tr('settings.models.confirmRemove', { name: entry.label || entry.id }), { ok: tr('settings.remove') }))) return;
      try {
        await adminApi('DELETE', `/integrations/models/${encodeURIComponent(entry.id)}`);
        await modelsChanged();
        refreshModels();
      } catch (err) { deps.toast(err.message); }
    }));
    return row;
  }

  /**
   * A form to register a model (`entry` null) or change one. `onDone` closes it. A new one comes
   * with a top part for how it is added (`kind`): `hosted` picks the provider from `servers`,
   * which gives the address, and can narrow its long model list; `own` has the presets of the
   * servers people run, each of which fills in its address and lists its models.
   */
  function modelForm(entry, status, onDone, { kind = '', servers = { providers: [], presets: [] } } = {}) {
    const form = el('form', 'cedar-set-inline cedar-set-endpoint');
    const input = (placeholder, value, label, type = 'text') => {
      const i = el('input');
      i.type = type;
      i.placeholder = placeholder;
      i.value = value;
      i.setAttribute('aria-label', label);
      i.spellcheck = false;
      i.autocapitalize = 'off';
      return i;
    };
    const slug = (text) => text.toLowerCase().replace(/[^a-z0-9._-]+/g, '-').replace(/^[^a-z0-9]+|-+$/g, '').slice(0, 64);
    const id = input(tr('settings.form.idPlaceholder'), entry?.id || '', tr('settings.form.id'));
    id.disabled = Boolean(entry);
    const label = input(tr('settings.form.labelPlaceholder'), entry?.label || '', tr('settings.form.label'));
    let idTouched = Boolean(entry);
    id.addEventListener('input', () => { idTouched = true; });
    label.addEventListener('input', () => { if (!idTouched) id.value = slug(label.value); });
    // The whole address, protocol and path included; cedar adds /v1 if the path is left off.
    const address = input(tr('settings.form.addressPlaceholder'), entry?.base_url || '', tr('settings.form.address'));
    const canSaveKey = Boolean(status.storage);
    const key = input(
      !canSaveKey ? tr('settings.form.keyNoStorage') : entry?.api_key_set ? tr('settings.form.keyKeep') : tr('settings.form.keyOptional'),
      '', tr('settings.form.key'), 'password',
    );
    key.autocomplete = 'off';
    key.disabled = !canSaveKey;
    const clearKey = el('label', 'cedar-set-check small plain');
    const clearBox = el('input');
    clearBox.type = 'checkbox';
    clearKey.append(clearBox, el('span', '', tr('settings.form.clearKey')));
    // The model name is picked from what the server lists: "List models" asks it (with the key
    // typed above, else the entry's saved one), and the picker offers those names only. An entry
    // being edited starts with what its server listed when it was last checked.
    const model = el('select');
    model.setAttribute('aria-label', tr('settings.form.modelName'));
    const listBtn = button(tr('settings.form.list'), () => listServerModels());
    const modelRow = el('div', 'cedar-set-server-models');
    modelRow.append(model, listBtn);
    // The model suggested among those a hosted provider listed, marked in the list.
    let suggestion = '';
    const suggestedModel = (names) => {
      const plain = (name) => name.toLowerCase().replace(/[^a-z0-9]/g, '');
      const wanted = (servers.providers.find((p) => p.base_url === address.value.trim()) || {}).suggested || [];
      for (const name of wanted) {
        const hits = names.filter((m) => plain(m).includes(plain(name)));
        if (hits.length) return hits.sort((a, b) => a.length - b.length)[0];
      }
      return '';
    };
    const fillModels = (names, selected) => {
      model.textContent = '';
      if (!names) {
        model.append(new Option(tr('settings.form.listFirst'), ''));
        model.disabled = true;
        return;
      }
      model.disabled = false;
      const options = [...names];
      if (selected && !options.includes(selected)) options.unshift(selected);
      model.append(new Option(options.length ? tr('settings.form.choose') : tr('settings.form.noModels'), ''));
      for (const m of options) model.append(new Option(m === selected && !names.includes(m) ? tr('settings.form.unlisted', { model: m }) : m === suggestion ? tr('settings.form.suggested', { model: m }) : m, m));
      model.value = selected && options.includes(selected) ? selected : options.length === 1 ? options[0] : '';
    };
    fillModels(entry ? entry.listed_models || [entry.model] : null, entry?.model || '');
    // A provider lists hundreds of models: what the server listed, narrowed by the words typed.
    let listed = null;
    const filter = input(tr('settings.add.filter'), '', tr('settings.add.filter'));
    filter.hidden = true;
    filter.addEventListener('input', () => {
      if (!listed) return;
      const words = filter.value.trim().toLowerCase().split(/\s+/).filter(Boolean);
      const shown = listed.filter((name) => words.every((word) => name.toLowerCase().includes(word)));
      fillModels(shown, shown.includes(model.value) ? model.value : '');
      model.dispatchEvent(new Event('change'));
    });
    // A new entry without a label or id yet takes its id from the chosen name.
    model.addEventListener('change', () => { if (!idTouched && !label.value.trim()) id.value = slug(model.value.split('/').pop()); });
    // The reasoning levels follow the chosen model until they are set by hand (see below).
    model.addEventListener('change', () => followModel());
    // A changed address or key may serve other models: list again before saving.
    const stale = () => {
      listed = null;
      suggestion = '';
      filter.value = '';
      filter.hidden = true;
      if (!model.disabled) fillModels(null);
    };
    address.addEventListener('input', stale);
    key.addEventListener('input', stale);
    clearBox.addEventListener('change', stale);
    // Enter in the address or key lists the models rather than saving the form.
    for (const i of [address, key]) {
      i.addEventListener('keydown', (e) => { if (e.key === 'Enter') { e.preventDefault(); listServerModels(); } });
    }
    async function listServerModels() {
      if (!address.value.trim()) { deps.toast(tr('settings.form.needAddress')); address.focus(); return; }
      const body = { base_url: address.value.trim() };
      if (key.value.trim()) body.api_key = key.value.trim();
      else if (entry && !clearBox.checked) body.id = entry.id;
      const previous = model.value || entry?.model || '';
      listBtn.disabled = true;
      listBtn.textContent = tr('settings.form.listing');
      try {
        const found = await adminApi('POST', '/integrations/server-models', body);
        suggestion = kind === 'hosted' ? suggestedModel(found.models || []) : '';
        // Nothing chosen before that this server has: start on the suggested one.
        fillModels(found.models || [], found.models?.includes(previous) ? previous : suggestion);
        listed = found.models || [];
        filter.value = '';
        filter.hidden = kind !== 'hosted' || listed.length < 8;
        model.dispatchEvent(new Event('change'));
        if (!found.models?.length) deps.toast(tr('settings.form.noModels'));
        model.focus();
      } catch (err) {
        fillModels(null);
        deps.toast(err.message);
      } finally {
        listBtn.disabled = false;
        listBtn.textContent = tr('settings.form.list');
      }
    }
    // The reasoning levels the model takes: one of the usual sets (/suggested-models.json), or,
    // under "Other…", whatever is typed. A set is an option whose value is its levels joined.
    // Reasoning levels need no choosing: they follow the chosen model (/suggested-models.json)
    // and show as one line. "Advanced" opens the controls: the usual sets of levels (or, under
    // "Other…", a list typed by hand) and the level used when a message picks none.
    const OTHER = '\u0000other';
    const levelSet = el('select', 'settings-input');
    levelSet.setAttribute('aria-label', tr('settings.form.levels'));
    levelSet.append(new Option(tr('settings.form.levelsNone'), ''));
    const presets = (servers.reasoning?.presets || []).map((set) => set.join(', '));
    for (const set of presets) levelSet.append(new Option(tr('settings.models.levels', { levels: set }), set));
    levelSet.append(new Option(tr('settings.add.other'), OTHER));
    const levels = input(tr('settings.form.levelsPlaceholder'), '', tr('settings.form.levels'));
    const defaultLevel = el('select', 'settings-input');
    defaultLevel.setAttribute('aria-label', tr('settings.form.defaultLevel'));
    const typed = () => levelSet.value === OTHER;
    const parseLevels = () => [...new Set((typed() ? levels.value : levelSet.value).split(',').map((l) => l.trim()).filter(Boolean))];
    const reasonText = el('span', '');
    const advancedBtn = el('button', 'settings-link', tr('settings.form.advanced'));
    advancedBtn.type = 'button';
    const reasonLine = el('p', 'cedar-set-note cedar-set-reasoning');
    reasonLine.append(reasonText, advancedBtn);
    const advanced = el('div', 'cedar-set-advanced');
    advanced.append(levelSet, levels, defaultLevel);
    const openAdvanced = (open) => {
      advanced.hidden = !open;
      advancedBtn.textContent = tr(open ? 'settings.form.advancedHide' : 'settings.form.advanced');
      advancedBtn.setAttribute('aria-expanded', String(open));
    };
    advancedBtn.addEventListener('click', () => openAdvanced(advanced.hidden));
    // The line, and the choices of default, as the controls stand.
    const fillDefault = (wanted) => {
      const current = wanted ?? defaultLevel.value;
      const list = parseLevels();
      defaultLevel.textContent = '';
      defaultLevel.append(new Option(tr('settings.form.defaultLevelServer'), ''));
      for (const l of list) defaultLevel.append(new Option(tr('settings.form.defaultLevelIs', { level: l }), l));
      defaultLevel.value = list.includes(current) ? current : '';
      defaultLevel.hidden = !list.length;
      reasonText.textContent = !list.length ? tr('settings.form.reasoningNone')
        : defaultLevel.value ? tr('settings.models.levelsDefault', { levels: list.join(', '), level: defaultLevel.value })
          : tr('settings.models.levels', { levels: list.join(', ') });
    };
    const showLevels = (list, preferred) => {
      const joined = list.join(', ');
      const known = !joined || presets.includes(joined);
      levelSet.value = known ? joined : OTHER;
      levels.value = known ? '' : joined;
      levels.hidden = known;
      fillDefault(preferred || '');
    };
    showLevels(entry?.reasoning_levels || [], entry?.default_reasoning || '');
    // A list typed by hand is shown where it can be read and changed.
    openAdvanced(typed());
    // What the chosen model takes, by the file's loose matching; none when no entry names it.
    let levelsTouched = false;
    const startModel = entry?.model || '';
    const followModel = () => {
      // Set by hand, or a saved entry whose model is as it was: left alone.
      if (levelsTouched || !model.value || model.value === startModel) return;
      const plain = (name) => name.toLowerCase().replace(/[^a-z0-9]/g, '');
      const hit = (servers.reasoning?.models || []).find((m) => plain(model.value).includes(plain(m.match)));
      showLevels(hit ? hit.levels : [], '');
    };
    levelSet.addEventListener('change', () => {
      levelsTouched = true;
      levels.hidden = !typed();
      if (typed()) levels.focus();
      fillDefault();
    });
    levels.addEventListener('input', () => { levelsTouched = true; fillDefault(); });
    defaultLevel.addEventListener('change', () => { levelsTouched = true; fillDefault(); });
    const { field: maxTokensField, slider: tokenSlider, value: tokenLimit } = tokenLimitField(entry?.max_tokens ?? DEFAULT_MAX_TOKENS);
    // Whether the model reads images is not asked: the list of known models says
    // (/suggested-models.json), and cedar tries a model the list doesn't name with a small image
    // when it is saved. One line shows which; "Advanced" has a dropdown to say it outright.
    const imagesSet = el('select', 'settings-input');
    imagesSet.setAttribute('aria-label', tr('settings.form.imagesLabel'));
    imagesSet.append(new Option(tr('settings.form.imagesAuto'), ''), new Option(tr('settings.form.imagesAccept'), 'yes'), new Option(tr('settings.form.imagesText'), 'no'));
    // A saved model keeps what it has; a new one, or one whose model is changed, is worked out.
    imagesSet.value = entry ? (entry.multimodal ? 'yes' : 'no') : '';
    let imagesTouched = false;
    const listedImages = () => {
      const plain = (name) => name.toLowerCase().replace(/[^a-z0-9]/g, '');
      return (servers.images || []).find((m) => plain(model.value).includes(plain(m.match)))?.images;
    };
    const imagesLine = el('p', 'cedar-set-note');
    const showImages = () => {
      const says = imagesSet.value ? imagesSet.value === 'yes' : listedImages();
      imagesLine.hidden = !model.value && !imagesSet.value;
      imagesLine.textContent = tr(says === undefined ? 'settings.form.imagesOnSave' : says ? 'settings.form.imagesYes' : 'settings.form.imagesNo');
    };
    imagesSet.addEventListener('change', () => { imagesTouched = true; showImages(); });
    model.addEventListener('change', () => {
      if (!imagesTouched && entry && model.value && model.value !== entry.model) imagesSet.value = '';
      showImages();
    });
    showImages();
    advanced.append(imagesSet);
    // Whether the model can watch a video: a screen recording goes to it whole when an action
    // is made from one (actions.js). Nothing tells this from the outside, so it is said here.
    const takesVideo = el('label', 'cedar-set-check small plain');
    const videoBox = el('input');
    videoBox.type = 'checkbox';
    videoBox.checked = Boolean(entry?.video);
    takesVideo.append(videoBox, el('span', '', tr('settings.form.video')));
    takesVideo.title = tr('settings.form.videoHelp');
    advanced.append(takesVideo);
    const makeDefault = el('label', 'cedar-set-check small plain');
    const defaultBox = el('input');
    defaultBox.type = 'checkbox';
    defaultBox.checked = Boolean(entry?.is_default);
    defaultBox.disabled = Boolean(entry?.is_default);
    makeDefault.append(defaultBox, el('span', '', tr('settings.form.makeDefault')));
    const saveBtn = button(entry ? tr('settings.checkSave') : tr('settings.form.checkAdd'), () => form.requestSubmit(), 'primary');
    if (kind === 'hosted') {
      const provider = el('select');
      provider.setAttribute('aria-label', tr('settings.add.provider'));
      for (const p of servers.providers) provider.append(new Option(p.name, p.base_url));
      provider.append(new Option(tr('settings.add.other'), ''));
      const docs = el('small', 'cedar-set-field-note');
      // The provider gives the address; one that is not on the list has its own typed in.
      const pick = () => {
        const chosen = servers.providers.find((p) => p.base_url === provider.value);
        address.value = chosen ? chosen.base_url : '';
        address.hidden = Boolean(chosen);
        docs.textContent = '';
        if (chosen) {
          const a = el('a', '', tr('settings.add.docs', { provider: chosen.name }));
          a.href = chosen.docs;
          a.target = '_blank';
          a.rel = 'noopener noreferrer';
          docs.append(a);
        }
        // Another provider's key is not this one's.
        key.value = '';
        stale();
      };
      provider.addEventListener('change', pick);
      pick();
      form.append(el('small', 'cedar-set-field-note', tr('settings.add.hostedAbout')), provider, docs, address, key, filter, modelRow, label, id);
    } else if (kind === 'own') {
      const presets = el('div', 'cedar-set-presets');
      presets.append(el('span', '', tr('settings.add.presets')));
      const hint = el('small', 'cedar-set-field-note');
      // The preset whose address is in the field is marked, with what that server needs.
      const mark = () => {
        const now = address.value.trim().replace(/\/+$/, '');
        hint.textContent = '';
        for (const b of presets.querySelectorAll('button')) {
          const preset = servers.presets[Number(b.dataset.preset)];
          const chosen = preset.base_url === now;
          b.classList.toggle('chosen', chosen);
          b.setAttribute('aria-pressed', String(chosen));
          if (chosen) hint.textContent = tr(preset.hint);
        }
      };
      servers.presets.forEach((preset, index) => {
        const b = button(preset.name, () => {
          address.value = preset.base_url;
          stale();
          mark();
          listServerModels();
        }, 'settings-ghost');
        b.dataset.preset = String(index);
        presets.append(b);
      });
      address.addEventListener('input', mark);
      if (servers.presets.length) form.append(presets, hint);
      form.append(address, key, modelRow, label, id);
    } else {
      form.append(id, label, address, key);
      if (entry?.api_key_set && canSaveKey) form.append(clearKey);
      form.append(modelRow);
    }
    form.append(reasonLine, imagesLine, advanced, maxTokensField, makeDefault);
    form.append(el('small', 'cedar-set-field-note', tr('settings.form.note')));
    form.append(saveBtn, button(tr('settings.cancel'), onDone));
    form.addEventListener('submit', async (e) => {
      e.preventDefault();
      if (!id.value.trim()) { deps.toast(tr('settings.form.needId')); id.focus(); return; }
      if (!address.value.trim()) { deps.toast(tr('settings.form.needAddress')); address.focus(); return; }
      if (model.disabled) { deps.toast(tr('settings.form.needList')); listBtn.focus(); return; }
      if (!model.value) { deps.toast(tr('settings.form.choose')); model.focus(); return; }
      const limit = tokenLimit();
      if (!Number.isInteger(limit) || limit < 1 || limit > MAX_MAX_TOKENS) {
        deps.toast(tr('settings.form.maxTokensRange', { max: MAX_MAX_TOKENS }));
        tokenSlider.focus();
        return;
      }
      const body = {
        base_url: address.value.trim(),
        model: model.value,
        label: label.value.trim() || model.value,
        reasoning_levels: parseLevels(),
        default_reasoning: defaultLevel.value,
        // Said outright under Advanced, or left to cedar with what the list says as a hint.
        ...(imagesSet.value ? { multimodal: imagesSet.value === 'yes' } : { detect_images: true, ...(listedImages() === undefined ? {} : { images_hint: listedImages() }) }),
        video: videoBox.checked,
        max_tokens: limit,
        is_default: defaultBox.checked,
      };
      if (key.value.trim()) body.api_key = key.value.trim();
      else if (clearBox.checked) body.api_key = '';
      saveBtn.disabled = true;
      saveBtn.textContent = tr('settings.checking');
      try {
        const saved = await adminApi('PUT', `/integrations/models/${encodeURIComponent(id.value.trim())}`, body);
        if (saved.images_checked === 'failed') deps.toast(tr('settings.form.imagesFailed', { model: saved.label || saved.model }));
        deps.toast(`${saved.label || saved.id}: ${tr('settings.models.at', { model: saved.model, url: saved.base_url })}`);
        await modelsChanged();
        refreshModels();
        refreshTools();
      } catch (err) {
        saveBtn.disabled = false;
        saveBtn.textContent = entry ? tr('settings.checkSave') : tr('settings.form.checkAdd');
        deps.toast(err.message);
      }
    });
    return form;
  }

  /**
   * The engines web search can use, in the order cedar takes them while nobody chose one: the one
   * in use says so, and any other that is set up has a button to use it instead.
   */
  function searchRows(status) {
    const engines = [
      ['searxng', 'SearXNG', searxngRow(status)],
      ['linkup', 'Linkup', linkupRow(status)],
      ['brave', 'Brave Search', braveRow(status)],
    ];
    // An older cedar doesn't say which engine it uses: it has no choice to offer.
    if (!status.web_search) return engines.map(([, , row]) => row);
    return engines.map(([engine, name, row]) => {
      if (!status[engine].configured) return row;
      const side = row.querySelector('.cedar-set-integration-side');
      if (status.web_search.engine === engine) {
        side.prepend(badge(tr('settings.search.inUse'), 'ok'));
        return row;
      }
      const use = button(tr('settings.search.use'), async () => {
        try {
          await adminApi('PUT', '/integrations/web-search', { engine });
          deps.toast(tr('settings.search.using', { name }));
          renderIntegrations();
          // The Tools page may show the same rows. The rest of it doesn't change, and drawing it
          // again would drop the switches flipped there and not saved yet.
          if (searchPanel?.isConnected && !searchPanel.hidden) connectPanel('search', searchPanel);
        } catch (err) { deps.toast(err.message); }
      });
      // First of the buttons: the badge then takes its place, and Remove doesn't move under the pointer.
      side.insertBefore(use, side.querySelector('button'));
      return row;
    });
  }

  function searxngRow(status) {
    // Its address is no secret, so cedar can keep it without storage for keys.
    return keyRow(status.searxng, true, {
      name: 'SearXNG',
      what: tr('settings.searxng.what'),
      path: '/integrations/searxng',
      saved: tr('settings.searxng.saved'),
      removeAsk: tr('settings.searxng.remove'),
      address: tr('settings.searxng.address'),
    });
  }

  function linkupRow(status) {
    return keyRow(status.linkup, status.storage, {
      name: 'Linkup',
      what: tr('settings.linkup.what'),
      path: '/integrations/linkup',
      saved: tr('settings.linkup.saved'),
      removeAsk: tr('settings.linkup.remove'),
    });
  }

  function braveRow(status) {
    return keyRow(status.brave, status.storage, {
      name: 'Brave Search',
      what: tr('settings.brave.what'),
      path: '/integrations/brave',
      saved: tr('settings.brave.saved'),
      removeAsk: tr('settings.brave.remove'),
    });
  }

  function bestbuyRow(status) {
    const b = status.bestbuy || {};
    if (b.enabled === false) {
      const { row, side } = integrationRow('Best Buy', tr('settings.bestbuy.off'));
      side.append(badge(tr('settings.off')));
      return row;
    }
    return keyRow(b, status.storage, {
      name: 'Best Buy',
      what: tr('settings.bestbuy.what'),
      path: '/integrations/bestbuy',
      saved: tr('settings.bestbuy.saved'),
      removeAsk: tr('settings.bestbuy.remove'),
    });
  }

  function serpapiRow(status) {
    const k = status.serpapi || {};
    if (k.enabled === false) {
      const { row, side } = integrationRow('SerpApi', tr('settings.serpapi.off'));
      side.append(badge(tr('settings.off')));
      return row;
    }
    return keyRow(k, status.storage, {
      name: 'SerpApi',
      what: tr('settings.serpapi.what'),
      path: '/integrations/serpapi',
      saved: tr('settings.serpapi.saved'),
      removeAsk: tr('settings.serpapi.remove'),
    });
  }

  function slackRow(status) {
    const k = status.slack || {};
    if (k.enabled === false) {
      const { row, side } = integrationRow('Slack', tr('settings.slack.off'));
      side.append(badge(tr('settings.off')));
      return row;
    }
    const row = keyRow(k, status.storage, {
      name: 'Slack',
      what: tr('settings.slack.what'),
      path: '/integrations/slack',
      saved: tr('settings.slack.saved'),
      removeAsk: tr('settings.slack.remove'),
    });
    // Whose token it is, so the admin sees which workspace cedar posts to.
    if (k.team) row.querySelector('.cedar-set-integration-main').append(el('small', '', tr('settings.slack.workspace', { team: k.team, user: k.user || '' })));
    return row;
  }

  /** The Slack app people connect their own accounts through (Settings → Tools): its client ID
   *  and secret, checked with Slack before they are saved. */
  function slackClientRow(status) {
    const c = status.slack_accounts;
    // A cedar from before people could connect their own, or one without Slack.
    if (!c?.enabled) return document.createDocumentFragment();
    const { row, main, side } = integrationRow(tr('settings.slackAccount.app'), tr('settings.slackAccount.what'));
    row.dataset.connection = 'slack';
    side.append(c.configured ? shortClientId(c.client_id) : badge(tr('settings.notSet')));
    if (c.source === 'env') side.append(badge(tr('settings.byEnv')));
    const how = [];
    if (c.redirect_uri) {
      const hint = el('small', 'cedar-set-hint');
      const [before, after] = tr('settings.slackAccount.redirect').split('{uri}');
      hint.append(before, el('code', '', c.redirect_uri), after ?? '');
      how.push(hint);
    }
    if (!c.configured && c.scopes?.length) {
      const hint = el('small', 'cedar-set-hint');
      const [before, after] = tr('settings.slackAccount.scopes').split('{scopes}');
      hint.append(before, el('code', '', c.scopes.join(', ')), after ?? '');
      how.push(hint);
    }
    if (how.length) main.append(folded(tr(c.configured ? 'settings.slackAccount.redirectUrl' : 'settings.slackAccount.how'), ...how));
    if (c.source === 'env' || !status.storage) return row;

    const edit = el('form', 'cedar-set-inline');
    edit.hidden = true;
    const field = (type, label) => {
      const input = el('input');
      input.type = type;
      input.autocomplete = 'off';
      input.spellcheck = false;
      input.placeholder = label;
      input.setAttribute('aria-label', label);
      return input;
    };
    const idInput = field('text', tr('settings.googleClient.id'));
    const secretInput = field('password', tr('settings.googleClient.secret'));
    const saveBtn = button(tr('settings.checkSave'), () => edit.requestSubmit(), 'primary');
    edit.append(idInput, secretInput, saveBtn, button(tr('settings.cancel'), () => { edit.hidden = true; }));
    edit.addEventListener('submit', async (e) => {
      e.preventDefault();
      if (!idInput.value.trim() || !secretInput.value.trim()) return;
      saveBtn.disabled = true;
      saveBtn.textContent = tr('settings.checking');
      try {
        await adminApi('PUT', '/integrations/slack/client', { client_id: idInput.value.trim(), client_secret: secretInput.value.trim() });
        deps.toast(tr('settings.slackAccount.saved'));
        renderConnections();
        refreshTools();
      } catch (err) {
        saveBtn.disabled = false;
        saveBtn.textContent = tr('settings.checkSave');
        deps.toast(err.message);
      }
    });
    side.append(button(c.configured ? tr('settings.replace') : tr('settings.slackAccount.add'), () => { edit.hidden = false; idInput.focus(); }, c.configured ? 'copy-btn' : 'primary'));
    if (c.configured) {
      side.append(button(tr('settings.remove'), async () => {
        if (!(await cedarConfirm(tr('settings.slackAccount.confirmRemove'), { ok: tr('settings.remove') }))) return;
        try {
          await adminApi('DELETE', '/integrations/slack/client');
          renderConnections();
          refreshTools();
        } catch (err) { deps.toast(err.message); }
      }));
    }
    main.append(edit);
    return row;
  }

  /**
   * A row for an API key cedar keeps for a tool: its last four characters and where it is set,
   * and, when cedar can store keys and the environment doesn't set it, a form to add or replace
   * it (cedar checks it first) and a button to remove it. `k` is the key's entry in cedar's
   * integration status, `{configured, source, last4}`. For a service reached by its address
   * instead (`{configured, source, url}`), `address` names the field, and the address is shown
   * whole: it is no secret.
   */
  function keyRow(k = {}, storage, { name, what, path, saved, removeAsk, address }) {
    const { row, main, side } = integrationRow(name, what);
    if (!k.configured) side.append(badge(tr('settings.notSet')));
    else if (address) main.append(el('code', '', k.url || ''));
    else side.append(badge(`••••${k.last4 || ''}`, 'ok'));
    if (k.source === 'env') side.append(badge(tr('settings.byEnv')));
    if (k.source === 'env' || !storage) return row;

    const edit = el('form', 'cedar-set-inline');
    edit.hidden = true;
    const input = el('input');
    input.type = address ? 'text' : 'password';
    input.autocomplete = 'off';
    if (address) {
      input.inputMode = 'url';
      input.spellcheck = false;
      input.value = k.url || '';
    }
    const label = address || tr('settings.apiKeyOf', { name });
    input.placeholder = label;
    input.setAttribute('aria-label', label);
    const saveBtn = button(tr('settings.checkSave'), () => edit.requestSubmit(), 'primary');
    edit.append(input, saveBtn, button(tr('settings.cancel'), () => { edit.hidden = true; }));
    edit.addEventListener('submit', async (e) => {
      e.preventDefault();
      if (!input.value.trim()) return;
      saveBtn.disabled = true;
      saveBtn.textContent = tr('settings.checking');
      try {
        await adminApi('PUT', path, { [address ? 'url' : 'api_key']: input.value.trim() });
        deps.toast(saved);
        renderIntegrations();
        refreshTools();
      } catch (err) {
        saveBtn.disabled = false;
        saveBtn.textContent = tr('settings.checkSave');
        deps.toast(err.message);
      }
    });
    const add = address ? tr('settings.addAddress') : tr('settings.addKey');
    side.append(button(k.configured ? tr('settings.replace') : add, () => { edit.hidden = false; input.focus(); }));
    if (k.configured) {
      side.append(button(tr('settings.remove'), async () => {
        if (!(await cedarConfirm(removeAsk, { ok: tr('settings.remove') }))) return;
        try {
          await adminApi('DELETE', path);
          renderIntegrations();
          refreshTools();
        } catch (err) { deps.toast(err.message); }
      }));
    }
    main.append(edit);
    return row;
  }

  // -- personal and community tools -----------------------------------------------------------------

  /** What a tool asks for, as short badges: hosts, secrets, packages, health data. */
  function permissionBadges(p = {}) {
    const out = [];
    if (p.health_data) out.push(badge(tr('settings.perm.health'), 'warn'));
    out.push(badge(p.network?.length ? tr('settings.perm.internet', { hosts: p.network.join(', ') }) : tr('settings.perm.noInternet')));
    if (p.secrets?.length) out.push(badge(tr('settings.perm.secrets', { count: p.secrets.length })));
    if (p.pip?.length) out.push(badge(tr('settings.perm.packages', { count: p.pip.length })));
    return out;
  }

  /** The tools in cedar's TOOLS_DIR, each with its secrets to fill in. `null` without TOOLS_DIR. */
  async function personalToolsBlock() {
    let info;
    try { info = await adminApi('GET', '/integrations/tools'); } catch (e) { return note(e.message, 'cedar-set-error'); }
    if (!info.tools_dir) return null;
    const wrap = el('div', 'cedar-set-help');
    if (!info.tools.length) {
      wrap.append(note(tr('settings.personal.none')));
      return wrap;
    }
    wrap.append(note(tr('settings.personal.intro')));
    for (const t of info.tools) wrap.append(personalToolRow(t, info.storage));
    return wrap;
  }

  function personalToolRow(t, storage) {
    const title = t.version ? `${t.name} ${t.version}` : t.name;
    const { row, main, side } = integrationRow(title, t.description);
    side.append(badge(t.source === 'marketplace' ? tr('settings.personal.community') : tr('settings.personal.local'), t.source === 'marketplace' ? '' : 'ok'));
    side.append(...permissionBadges({ network: t.network, secrets: t.secrets.map((x) => x.name), pip: t.pip, health_data: t.health_data }));
    if (t.author) main.append(el('small', '', tr('settings.by', { author: t.author })));
    if (t.health_data) main.append(note(tr('settings.personal.health'), 'cedar-set-warn-text cedar-set-note'));
    for (const secret of t.secrets) main.append(toolSecretRow(t.name, secret, storage));
    if (t.pip.length) {
      side.append(button(tr('settings.personal.reinstall'), async (e) => {
        const b = e.currentTarget;
        b.disabled = true;
        b.textContent = tr('settings.installing');
        try {
          await adminApi('POST', `/integrations/tools/${t.name}/setup`);
          deps.toast(tr('settings.personal.installed', { name: t.name }));
        } catch (err) { deps.toast(err.message); }
        b.disabled = false;
        b.textContent = tr('settings.personal.reinstall');
      }));
    }
    if (t.source === 'marketplace') {
      side.append(button(tr('settings.personal.uninstall'), async () => {
        if (!(await cedarConfirm(tr('settings.personal.confirmUninstall', { name: t.name }), { ok: tr('settings.personal.uninstall') }))) return;
        try {
          await adminApi('DELETE', `/integrations/marketplace/${t.name}`);
          deps.toast(tr('settings.personal.uninstalled', { name: t.name }));
          renderIntegrations();
          refreshTools();
        } catch (err) { deps.toast(err.message); }
      }));
    }
    return row;
  }

  /** One secret a tool declares: saved or not, with a form to set it. Values are never shown. */
  function toolSecretRow(tool, secret, storage) {
    const line = el('div', 'cedar-set-inline');
    const label = el('small', '', `${secret.optional ? tr('settings.secret.optional', { name: secret.name }) : secret.name}${secret.description ? ` — ${secret.description}` : ''}`);
    line.append(label, badge(secret.saved ? tr('settings.secret.saved') : tr('settings.notSet'), secret.saved ? 'ok' : ''));
    if (!storage) return line;
    const input = el('input');
    input.type = 'password';
    input.autocomplete = 'off';
    input.placeholder = secret.name;
    input.setAttribute('aria-label', `${tool} ${secret.name}`);
    input.hidden = true;
    const save = button(tr('settings.save'), async () => {
      if (!input.value) return;
      try {
        await adminApi('PUT', `/integrations/tools/${tool}/secrets/${secret.name}`, { value: input.value });
        deps.toast(tr('settings.secret.savedFor', { name: secret.name, tool }));
        renderIntegrations();
      } catch (err) { deps.toast(err.message); }
    }, 'primary');
    save.hidden = true;
    const edit = button(secret.saved ? tr('settings.replace') : tr('settings.secret.set'), () => { input.hidden = false; save.hidden = false; edit.hidden = true; input.focus(); });
    line.append(input, save, edit);
    if (secret.saved) {
      line.append(button(tr('settings.remove'), async () => {
        try {
          await adminApi('DELETE', `/integrations/tools/${tool}/secrets/${secret.name}`);
          renderIntegrations();
        } catch (err) { deps.toast(err.message); }
      }));
    }
    return line;
  }

  let lastRegistry = '';  // the registry's index URL, from the last marketplace listing

  /** The community registry's tools, to install or update. `null` when cedar has no registry. */
  async function marketplaceBlock(refresh = false) {
    let market;
    try {
      market = await adminApi('GET', `/integrations/marketplace${refresh ? '?refresh=true' : ''}`);
      lastRegistry = market.registry || '';
    } catch (e) {
      if (e.status === 409) return null;  // no TOOLS_REGISTRY_URL on cedar
      return note(e.message, 'cedar-set-error');
    }
    const wrap = el('div', 'cedar-set-help');
    wrap.append(note(tr('settings.market.intro')));
    if (!market.installable) wrap.append(note(tr('settings.market.noToolsDir'), 'cedar-set-error'));
    if (!market.tools.length) wrap.append(note(tr('settings.market.empty')));
    for (const l of market.tools) wrap.append(listingRow(l, market.installable));
    wrap.append(button(tr('settings.market.checkUpdates'), async () => {
      const fresh = await marketplaceBlock(true);
      if (fresh) wrap.replaceWith(fresh);
    }));
    return wrap;
  }

  function listingRow(l, installable) {
    const { row, main, side } = integrationRow(`${l.name} ${l.version}`, l.summary);
    const by = [l.author && tr('settings.by', { author: l.author }), l.category, l.license].filter(Boolean).join(' · ');
    if (by) main.append(el('small', '', by));
    side.append(...permissionBadges(l.permissions));
    if (l.reviewed) side.append(badge(tr('settings.market.reviewed'), 'ok'));
    if (l.conflict) {
      main.append(note(tr('settings.market.conflict', { reason: l.conflict }), 'cedar-set-note'));
      return row;
    }
    if (l.installed && !l.installed.update_available) {
      side.append(badge(tr('settings.market.installedVersion', { version: l.installed.version }), 'ok'));
      return row;
    }
    if (!installable) return row;
    const label = l.installed ? tr('settings.market.updateFrom', { version: l.installed.version }) : tr('settings.market.install');
    side.append(button(label, async (e) => {
      const b = e.currentTarget;  // null once the event is done, so before the confirmation
      if (!(await cedarConfirm(installQuestion(l), { ok: l.installed ? tr('settings.market.update') : tr('settings.market.install') }))) return;
      b.disabled = true;
      b.textContent = tr('settings.installing');
      try {
        await adminApi('POST', `/integrations/marketplace/${l.name}/install`, { accept: l.permissions });
        deps.toast(tr('settings.market.installed', { name: l.name, version: l.version }));
        renderIntegrations();
        refreshTools();
      } catch (err) {
        deps.toast(err.message);
        b.disabled = false;
        b.textContent = label;
      }
    }, 'primary'));
    return row;
  }

  /** What installing a tool lets it do, spelled out for the confirmation. */
  function installQuestion(l) {
    const p = l.permissions || {};
    const tool = `${l.name} ${l.version}`;
    const lines = [l.author ? tr('settings.install.askBy', { tool, author: l.author }) : tr('settings.install.ask', { tool }), '', tr('settings.install.able')];
    lines.push(`• ${p.network?.length ? tr('settings.install.reach', { hosts: p.network.join(', ') }) : tr('settings.install.offline')}`);
    if (p.secrets?.length) lines.push(`• ${tr('settings.install.secrets', { secrets: p.secrets.join(', ') })}`);
    if (p.pip?.length) lines.push(`• ${tr('settings.install.packages', { packages: p.pip.join(', ') })}`);
    lines.push(`• ${tr('settings.install.files')}`);
    if (p.health_data) {
      lines.push('', tr('settings.install.health'));
    }
    if (!l.reviewed) lines.push('', tr('settings.install.unreviewed'));
    return lines.join('\n');
  }

  /** cedar's max image size: attached images with a longer side are scaled down to it. */
  function imageSizeRow() {
    return serverSettingRow({
      title: tr('settings.imageSize.title'),
      desc: tr('settings.imageSize.desc'),
      key: 'max_image_side',
      unit: 'px',
      label: tr('settings.imageSize.label'),
      range: (d) => [d.min_max_image_side ?? 256, d.max_max_image_side ?? 8192],
      fallback: 1568,
      shown: (n) => `${n} px`,
      saved: (n) => tr('settings.imageSize.saved', { size: String(n) }),
    });
  }

  /** How long a conversation's sandbox keeps running after a turn before cedar pauses it. */
  function sandboxIdleRow() {
    const minutes = (n) => tr('settings.idle.minutes', { count: n });
    return serverSettingRow({
      title: tr('settings.idle.title'),
      desc: tr('settings.idle.desc'),
      key: 'sandbox_idle_minutes',
      unit: 'min',
      label: tr('settings.idle.label'),
      range: (d) => [0, d.max_sandbox_idle_minutes ?? 1440],
      fallback: 10,
      shown: (n) => (n === 0 ? tr('settings.idle.now') : minutes(n)),
      saved: (n) => (n === 0 ? tr('settings.idle.savedNow') : tr('settings.idle.saved', { minutes: minutes(n) })),
    });
  }

  /** A number in cedar's server-wide settings (`/integrations/settings`), saved on its own: the
   * other settings are left out of the request, so they keep their values. Empty is the default.
   * `o.settings` is the settings when already loaded; `o.after` redraws the page once saved. */
  async function serverSettingRow(o) {
    const { row, main, side } = integrationRow(o.title, o.desc);
    let settings = o.settings;
    try {
      settings ??= await adminApi('GET', '/integrations/settings');
    } catch (err) {
      side.append(badge(tr('settings.unavailable')));
      main.append(el('small', '', err.message));
      return row;
    }
    const d = settings.defaults || {};
    const fallback = d[o.key] ?? o.fallback;
    const [min, max] = o.range(d);
    const form = el('form', 'cedar-set-inline');
    const input = el('input');
    input.type = 'number';
    input.min = String(min);
    input.max = String(max);
    input.step = '1';
    input.placeholder = tr('settings.defaultValue', { value: String(fallback) });
    input.value = settings[o.key] ?? '';
    input.setAttribute('aria-label', o.label);
    const saveBtn = button(tr('settings.save'), () => form.requestSubmit(), 'primary');
    form.append(input, el('span', '', o.unit), saveBtn);
    form.addEventListener('submit', async (e) => {
      e.preventDefault();
      if (!input.reportValidity()) return;
      saveBtn.disabled = true;
      try {
        const saved = await adminApi('PUT', '/integrations/settings', { [o.key]: input.value ? Number(input.value) : null });
        deps.toast(o.saved(saved[o.key] ?? fallback));
        (o.after || renderIntegrations)();
      } catch (err) {
        saveBtn.disabled = false;
        deps.toast(err.message);
      }
    });
    const value = settings[o.key];
    side.append(badge(value != null ? o.shown(value) : tr('settings.models.default'), 'ok'));
    main.append(form);
    return row;
  }

  const GOOGLE_CONSOLE = {
    apis: 'https://console.cloud.google.com/apis/library',
    consent: 'https://console.cloud.google.com/auth/overview',
    credentials: 'https://console.cloud.google.com/apis/credentials',
  };

  /** `text` with its `{link}` replaced by a link to `href` that reads `label`, as nodes. */
  function withLink(text, href, label) {
    const [before, after] = text.split('{link}');
    const link = el('a', '', label);
    link.href = href;
    link.target = '_blank';
    link.rel = 'noreferrer';
    return [before, link, after ?? ''];
  }

  /** `id` short enough for a badge: the number Google puts in front of `-….apps.googleusercontent.com`. */
  function shortClientId(id = '') {
    const m = /^(\d+)-/.exec(id);
    const short = m ? `${m[1]}-…` : id.length > 18 ? `${id.slice(0, 16)}…` : id;
    const b = badge(short, 'ok');
    b.title = id;
    return b;
  }

  /** The fields for an OAuth client's ID and secret. The console's "Download JSON" file, pasted
   *  whole into either, fills both. */
  function googleClientInputs() {
    const input = (type, label) => {
      const i = el('input');
      i.type = type;
      i.autocomplete = 'off';
      i.spellcheck = false;
      i.placeholder = tr(label);
      i.setAttribute('aria-label', tr(label));
      return i;
    };
    const idInput = input('text', 'settings.googleClient.id');
    const secretInput = input('password', 'settings.googleClient.secret');
    const fromJson = (e) => {
      const text = e.clipboardData?.getData('text') || '';
      if (!text.trim().startsWith('{')) return;
      let parsed;
      try { parsed = JSON.parse(text); } catch { return; }
      const client = parsed?.installed || parsed?.web || parsed;
      if (!client?.client_id || !client?.client_secret) return;
      e.preventDefault();
      idInput.value = client.client_id;
      secretInput.value = client.client_secret;
      deps.toast(tr('settings.googleClient.pasted'));
    };
    idInput.addEventListener('paste', fromJson);
    secretInput.addEventListener('paste', fromJson);
    return [idInput, secretInput];
  }

  /** What an OAuth client of the Web application kind has to allow. */
  function redirectHint(uri) {
    const hint = el('small', 'cedar-set-hint');
    const [before, after] = tr('settings.googleClient.redirect').split('{uri}');
    hint.append(before, el('code', '', uri), after ?? '');
    return hint;
  }

  /**
   * The Google accounts besides the main one, each with a name and maybe an OAuth client of its
   * own, and a form that connects another. `g`: `{accounts, can_add, redirect_uri}`; `client`:
   * whether the server has a client one can go through. `connect(body)` starts a sign-in,
   * `remove(id)` disconnects one. `null` when there is nothing to show.
   */
  function moreGoogle(g, { client, connect, remove }) {
    const accounts = g.accounts || [];
    if (!accounts.length && !g.can_add) return null;
    const box = el('div', 'cedar-set-accounts');
    const attempt = async (work) => { try { await work(); } catch (err) { deps.toast(err.message); } };
    for (const a of accounts) {
      const line = el('div', 'cedar-set-account');
      const who = el('div', 'cedar-set-account-who');
      who.append(el('strong', '', a.label), badge(a.account || tr('settings.google.connected'), 'ok'));
      if (a.client_id) {
        const own = badge(tr('settings.google.more.ownClient'));
        own.title = a.client_id;
        who.append(own);
      }
      const side = el('div', 'cedar-set-integration-side');
      side.append(
        button(tr('settings.google.disconnect'), async () => {
          if (!(await cedarConfirm(tr('settings.google.more.confirm', { name: a.label }), { ok: tr('settings.google.disconnect') }))) return;
          attempt(() => remove(a.id));
        }),
        button(tr('settings.google.reconnect'), () => attempt(() => connect({ id: a.id })), 'copy-btn'),
      );
      line.append(who, side);
      if (a.missing_scopes?.length) {
        const scopes = a.missing_scopes.map((s) => s.replace('https://www.googleapis.com/auth/', ''));
        line.append(el('small', 'cedar-set-hint cedar-set-warn-text', tr('settings.google.missingScopes', { scopes: scopes.join(', ') })));
      }
      box.append(line);
    }
    if (accounts.length) box.append(el('small', 'cedar-set-hint', tr('settings.google.more.what')));
    if (!g.can_add) return box;

    const form = el('form', 'cedar-set-account-form');
    form.hidden = true;
    const name = el('input');
    name.type = 'text';
    name.maxLength = 40;
    name.autocomplete = 'off';
    name.placeholder = tr('settings.google.more.name');
    name.setAttribute('aria-label', tr('settings.google.more.name'));
    const [idInput, secretInput] = googleClientInputs();
    name.required = true;
    idInput.required = secretInput.required = !client;
    const go = button(tr('settings.google.more.connect'), () => form.requestSubmit(), 'primary');
    const open = button(tr('settings.google.more.add'), () => { form.hidden = false; open.hidden = true; name.focus(); }, 'settings-ghost');
    const fields = el('div', 'cedar-set-inline');
    fields.append(name, idInput, secretInput, go, button(tr('settings.cancel'), () => { form.hidden = true; open.hidden = false; }));
    form.append(fields, el('small', 'cedar-set-hint', tr(client ? 'settings.google.more.hint' : 'settings.google.more.hintNoClient')));
    if (g.redirect_uri) form.append(redirectHint(g.redirect_uri));
    form.addEventListener('submit', async (e) => {
      e.preventDefault();
      go.disabled = true;
      const body = { label: name.value.trim() };
      if (idInput.value.trim() || secretInput.value.trim()) Object.assign(body, { client_id: idInput.value.trim(), client_secret: secretInput.value.trim() });
      await attempt(() => connect(body));
      go.disabled = false;
    });
    box.append(open, form);
    return box;
  }

  /** Send the browser to a sign-in page. `post(query)` asks for its address. The desktop app's web
   *  view can't do every way of signing in to Google (passkeys, Sign in with Apple): the app opens
   *  the page in the default browser (desktop/src/window.rs), and `true` comes back. */
  async function goSignIn(post) {
    const app = window.__CEDAR_DESKTOP_APP__ === true;
    const { url } = await post(app ? '?browser=1' : '');
    if (!app) { location.assign(url); return false; }
    cedarAskApp(`/__cedar-app/open?url=${encodeURIComponent(url)}`);
    deps.toast(tr('settings.google.continueInBrowser'));
    return true;
  }

  /**
   * The Google OAuth client "Connect Google" goes through: which one is saved and where it came
   * from, how to make one in the Google Cloud console, and a form that takes its ID and secret
   * (or the JSON file the console downloads, pasted into either field). The redirect URI the
   * sign-in uses is shown, for a client of the Web application kind; a Desktop app client
   * accepts the loopback address without it.
   */
  function googleClientRow(status) {
    const g = status.google || {};
    const c = g.client || {};
    const { row, main, side } = integrationRow(c.configured ? tr('settings.googleClient.title') : tr('settings.google.block'), tr('settings.googleClient.what'));
    if (!g.enabled) {
      side.append(badge(tr('settings.off')));
      main.append(el('small', '', tr('settings.google.disabled')));
      return row;
    }
    if (c.source === 'env') {
      side.append(shortClientId(c.client_id), badge(tr('settings.byEnv')));
      return row;
    }
    if (c.configured) side.append(shortClientId(c.client_id));
    else side.append(badge(tr('settings.notSet')));
    if (!status.storage) return row;

    const how = [];
    if (!c.configured) {
      const steps = el('ol', 'cedar-set-steps');
      const step = (nodes) => { const li = el('li'); li.append(...nodes); steps.append(li); };
      step(withLink(tr('settings.googleClient.step1'), GOOGLE_CONSOLE.apis, tr('settings.googleClient.step1Link')));
      step(withLink(tr('settings.googleClient.step2'), GOOGLE_CONSOLE.consent, tr('settings.googleClient.step2Link')));
      step(withLink(tr('settings.googleClient.step3'), GOOGLE_CONSOLE.credentials, tr('settings.googleClient.step3Link')));
      how.push(steps);
    }
    if (g.redirect_uri) how.push(redirectHint(g.redirect_uri));
    if (how.length) main.append(c.configured ? how[0] : folded(tr('settings.googleClient.how'), ...how));

    const edit = el('form', 'cedar-set-inline');
    edit.hidden = true;
    const [idInput, secretInput] = googleClientInputs();
    const saveBtn = button(tr('settings.checkSave'), () => edit.requestSubmit(), 'primary');
    edit.append(idInput, secretInput, saveBtn, button(tr('settings.cancel'), () => { edit.hidden = true; }));
    edit.addEventListener('submit', async (e) => {
      e.preventDefault();
      if (!idInput.value.trim() || !secretInput.value.trim()) return;
      saveBtn.disabled = true;
      saveBtn.textContent = tr('settings.checking');
      try {
        await adminApi('PUT', '/integrations/google/client', { client_id: idInput.value.trim(), client_secret: secretInput.value.trim() });
        deps.toast(tr('settings.googleClient.saved'));
        renderConnections();
        refreshTools();
      } catch (err) {
        saveBtn.disabled = false;
        saveBtn.textContent = tr('settings.checkSave');
        deps.toast(err.message);
      }
    });
    side.append(button(c.configured ? tr('settings.replace') : tr('settings.googleClient.add'), () => { edit.hidden = false; idInput.focus(); }, c.configured ? 'copy-btn' : 'primary'));
    if (c.configured) {
      side.append(button(tr('settings.remove'), async () => {
        if (!(await cedarConfirm(tr('settings.googleClient.confirmRemove'), { ok: tr('settings.remove') }))) return;
        try {
          await adminApi('DELETE', '/integrations/google/client');
          renderConnections();
          refreshTools();
        } catch (err) { deps.toast(err.message); }
      }));
    }
    main.append(edit);
    return row;
  }

  function googleRow(status) {
    const g = status.google || {};
    const names = (g.services || []).map((s) => s[0].toUpperCase() + s.slice(1));
    const services = new Intl.ListFormat(cedarI18n.locale, { type: 'conjunction' }).format(names.length ? names : ['Gmail', 'Calendar']);
    const { row, main, side } = integrationRow(tr('settings.google.title'), tr('settings.google.desc', { services }));
    if (!g.enabled) {
      side.append(badge(tr('settings.off')));
      return row;
    }
    if (g.source === 'env') {
      side.append(badge(tr('settings.google.connected'), 'ok'), badge(tr('settings.byEnv')));
      return row;
    }
    if (g.configured) side.append(badge(g.account || tr('settings.google.connected'), 'ok'));
    else side.append(badge(tr('settings.google.notConnected')));
    if (g.missing_scopes?.length) {
      // Tools added since the account was connected ask for more than it granted.
      const names = g.missing_scopes.map((s) => s.replace('https://www.googleapis.com/auth/', ''));
      main.append(el('small', 'cedar-set-hint cedar-set-warn-text', tr('settings.google.missingScopes', { scopes: names.join(', ') })));
    }
    if (!status.storage) return row;
    if (!g.client?.configured) {
      main.append(el('small', 'cedar-set-hint', tr('settings.google.needsClient')));
      return row;
    }
    if (g.configured) {
      side.append(button(tr('settings.google.disconnect'), async () => {
        if (!(await cedarConfirm(tr('settings.google.confirmDisconnect'), { ok: tr('settings.google.disconnect') }))) return;
        try {
          await adminApi('DELETE', '/integrations/google');
          renderConnections();
          refreshTools();
        } catch (err) { deps.toast(err.message); }
      }));
    }
    side.append(button(g.configured ? tr('settings.google.reconnect') : tr('settings.google.connect'), async () => {
      try {
        // Opened in the browser: this page checks again when the app's window comes forward.
        if (await goSignIn((q) => adminApi('POST', `/integrations/google/connect${q}`))) {
          awaitBrowserSignIn((now) => now.configured && !now.missing_scopes?.length);
        }
      } catch (err) { deps.toast(err.message); }
    }, g.configured ? 'copy-btn' : 'primary'));
    return row;
  }

  /** After "Connect Google" went to the browser: when the app's window comes forward again, show
   *  Google's status anew, until `connected(google)` (or ten minutes have passed). */
  let browserSignIn = null;
  function awaitBrowserSignIn(connected) {
    browserSignIn?.();
    const until = Date.now() + 10 * 60 * 1000;
    const check = async () => {
      if (document.visibilityState === 'hidden') return;
      if (Date.now() > until) return stop();
      try {
        const status = await adminApi('GET', '/integrations');
        if (status?.google && connected(status.google)) {
          stop();
          deps.toast(tr('settings.google.connectedToast'));
        }
      } catch { /* checked again next time */ }
      if (document.getElementById('settings-dialog')?.open) renderConnections();
      refreshTools();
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

  // Another page changed what cedar offers (MCP servers): the next picker shows the new list.
  document.addEventListener('cedar-tools-changed', () => { refreshTools(); });

  /** Loads cedar's tools again after a change to what it offers (a key, an account, an installed
   *  tool) and repaints the Tools page, keeping the unsaved edits. */
  async function refreshTools() {
    try { await loadCatalog(true); } catch { /* the next render retries */ }
    if (pending !== undefined) {
      pending = encode(decode(pending)) ?? [ALL]; // a new chat's choice, without what is gone
      updateChip();
    }
    if (!document.getElementById('settings-dialog')?.open) return;
    if (toolState) {
      toolState = decode(draft.tools);
      const n = toolChanges();
      // An edited draft names only what the page shows, as a group may be gone; else it is as saved.
      draft.tools = n ? encode(toolState) : prefs.tools;
      shell()?.setDirty('tools', n);
      if (toolsSection) paintTools(toolsSection);
    } else {
      // Still loading, or that failed: nothing was edited yet.
      if (toolsSection) renderTools(toolsSection);
      if (modelSection) renderModel(modelSection);
    }
    shell()?.refresh();
  }

  // -- the composer's Tools button ---------------------------------------------------------------

  /** The open conversation's own tools, a new chat's pending choice, or undefined for the defaults. */
  function override() {
    const c = deps.current();
    if (c) return c.tools ?? undefined;
    return pending;
  }

  function updateChip() {
    if (!chip) return;
    const own = override();
    const differs = own !== undefined && prefs && !sameSelection(own, prefs.tools);
    chip.classList.toggle('custom', own !== undefined && (prefs ? differs : true));
    chip.title = own === undefined ? tr('settings.chip.defaults') : tr('settings.chip.custom');
  }

  async function openMenu() {
    try {
      await loadCatalog();
      if (!prefs) prefs = await deps.api('GET', '/settings');
    } catch (e) {
      deps.toast(e.message);
      return;
    }
    if (!menu) {
      menu = el('dialog', 'cedar-set-menu');
      menu.setAttribute('aria-label', tr('settings.chip.menuTitle'));
      document.body.append(menu);
    }
    const own = override();
    let state = decode(own === undefined ? prefs.tools : own);
    let chosen = own;
    const apply = button(tr('settings.chip.apply'), () => save(chosen), 'primary');
    const head = el('div', 'cedar-set-menu-head');
    head.append(el('h3', '', tr('settings.chip.menuTitle')), button(tr('settings.close'), () => menu.close()));
    const picker = toolPicker(state, (s) => { state = s; chosen = encode(s); }, { detailed: false });
    const actions = el('div', 'cedar-set-actions');
    actions.append(button(tr('settings.chip.useDefaults'), () => save(undefined)), apply);
    menu.replaceChildren(head, note(tr('settings.chip.alwaysOn')), picker, actions);
    menu.showModal();

    async function save(tools) {
      const c = deps.current();
      if (!c) {
        // A new chat: applied when the conversation is created (see beforeSend).
        pending = tools === undefined ? undefined : tools ?? [ALL];
        menu.close();
        updateChip();
        return;
      }
      try {
        const body = { tools: tools === undefined ? null : tools ?? [ALL] };
        const updated = await deps.api('PUT', `/conversations/${c.id}/tools`, body);
        c.tools = updated.tools;
        menu.close();
        updateChip();
      } catch (e) {
        deps.toast(e.message);
      }
    }
  }

  /** Call right after a new chat's conversation is created, before its first message. */
  async function beforeSend(conversation) {
    if (pending === undefined) return;
    const tools = pending;
    pending = undefined;
    const updated = await deps.api('PUT', `/conversations/${conversation.id}/tools`, { tools });
    conversation.tools = updated.tools;
    updateChip();
  }

  /** Call when another conversation (or a new chat) is opened. */
  function conversationChanged() {
    if (deps.current()) pending = undefined;
    updateChip();
  }

  // -- wiring ------------------------------------------------------------------------------------

  /** After "Connect Google" or "Connect Slack", the redirect lands on /?integrations=…: report it and reopen Settings. */
  function reportRedirect() {
    const params = new URLSearchParams(location.search);
    const outcome = params.get('integrations');
    if (!outcome) return;
    history.replaceState(null, '', location.pathname + location.hash);
    const slack = params.get('service') === 'Slack';
    const connected = tr(slack ? 'settings.slackAccount.connectedToast' : 'settings.google.connectedToast');
    deps.toast(outcome === 'connected' ? connected : `${slack ? 'Slack' : 'Google'}: ${params.get('message') || tr('settings.google.notConnectedLower')}`);
    const btn = document.getElementById('settings-btn');
    if (btn) { btn.dataset.page = params.get('own') || slack ? 'tools' : 'mcp'; btn.click(); }
  }

  function bind() {
    integrationsSection = document.getElementById('integrations-section');
    // The pages of the Settings dialog; settings-shell.js opens it and calls render each time.
    const s = shell();
    if (s) {
      s.register({
        id: 'tools', label: tr('settings.tools.title'), title: tr('settings.tools.title'),
        description: tr('settings.tools.description'),
        render: renderTools, summary: toolsSummary, save: submit, footer: true,
      });
      s.register({
        id: 'model', label: tr('settings.model.title'), title: tr('settings.model.title'),
        description: tr('settings.model.description'),
        render: renderModel, summary: modelSummary, save: submit, footer: true,
      });
      s.register({
        id: 'server', label: tr('settings.server.title'), title: tr('settings.server.title'),
        description: tr('settings.server.description'),
        render: renderIntegrations, summary: () => null,
        tag: () => (deps?.config()?.admin_enabled && unlocked() ? 'UNLOCKED' : 'ADMIN'),
        actions: serverActions, footer: false,
      });
      if (typeof cedarTrace !== 'undefined') {
        const body = document.getElementById('settings-body');
        if (body && !body.querySelector('.settings-page[data-page="expert"]')) {
          const page = el('section', 'settings-page');
          page.dataset.page = 'expert';
          page.hidden = true;
          body.append(page);
        }
        s.register({
          id: 'expert', label: tr('trace.settings.title'), title: tr('trace.settings.title'),
          description: tr('trace.settings.description'),
          render: renderExpert, summary: () => tr(cedarTrace.enabled() ? 'settings.on' : 'settings.off'), footer: false,
        });
      }
      s.register({
        id: 'advanced', label: tr('settings.advanced.title'), title: tr('settings.advanced.title'),
        description: tr('settings.advanced.description'),
        render: renderAdvanced, summary: advancedSummary, footer: false,
      });
    }
    if (deps.anchor) {
      chip = button(tr('settings.tools.title'), openMenu, 'copy-btn cedar-set-chip');
      chip.setAttribute('aria-label', tr('settings.chip.menuTitle'));
      deps.anchor.after(chip);
      updateChip();
    }
  }

  function init(helpers) {
    deps = helpers;
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', bind);
    else bind();
  }

  /** Call once the app has its config and access token: loads the defaults and reports the
   *  outcome of a "Connect Google" redirect. */
  function start() {
    deps.api('GET', '/settings').then((p) => { prefs = p; updateChip(); }).catch(() => {});
    reportRedirect();
    openFromApp();
  }

  /** The Mac app's "Settings…" menu item loads the chat with ?app-settings=1: open the dialog. */
  function openFromApp() {
    const params = new URLSearchParams(location.search);
    if (!params.has('app-settings')) return;
    params.delete('app-settings');
    const query = params.toString();
    history.replaceState(null, '', location.pathname + (query ? `?${query}` : '') + location.hash);
    document.getElementById('settings-btn')?.click();
  }

  // -- setting Cedar up the first time (setup.js) -------------------------------------------------

  const plainName = (name) => String(name).toLowerCase().replace(/[^a-z0-9]/g, '');

  /** Whether this browser may add a model: everyone may by default (CHAT_MODELS_ACCESS=users),
   *  else whoever has the admin password in. */
  const canAddModels = () => modelsOpen() || Boolean(deps.config().admin_enabled && unlocked());

  /** The names a model server lists, asked by cedar (it is cedar that will call the model). */
  async function modelsAt(baseUrl, apiKey) {
    const body = { base_url: baseUrl };
    if (apiKey) body.api_key = apiKey;
    return (await adminApi('POST', '/integrations/server-models', body)).models || [];
  }

  /** The listed model to start on: the first of the names known to work well, else the first. */
  function suggestedAmong(names, wanted) {
    for (const name of wanted || []) {
      const hits = names.filter((m) => plainName(m).includes(plainName(name)));
      if (hits.length) return hits.sort((a, b) => a.length - b.length)[0];
    }
    return names[0] || '';
  }

  /** Register `model` at `baseUrl` as the default, with everything the form would ask worked
   *  out: its reasoning levels and whether it reads images come from the list of known models
   *  (cedar tries one the list doesn't name with a small image). cedar checks the server first. */
  async function addFirstModel({ baseUrl, apiKey, model }) {
    const servers = await modelServers();
    const levels = (servers.reasoning?.models || []).find((m) => plainName(model).includes(plainName(m.match)))?.levels || [];
    const images = (servers.images || []).find((m) => plainName(model).includes(plainName(m.match)))?.images;
    const name = model.split('/').pop();
    const id = name.toLowerCase().replace(/[^a-z0-9._-]+/g, '-').replace(/^[^a-z0-9]+|-+$/g, '').slice(0, 64) || 'model';
    const body = {
      base_url: baseUrl,
      model,
      label: name,
      reasoning_levels: levels,
      default_reasoning: '',
      detect_images: true,
      ...(images === undefined ? {} : { images_hint: images }),
      video: false,
      max_tokens: DEFAULT_MAX_TOKENS,
      is_default: true,
    };
    if (apiKey) body.api_key = apiKey;
    const saved = await adminApi('PUT', `/integrations/models/${encodeURIComponent(id)}`, body);
    await modelsChanged();
    return saved;
  }

  /** What the desktop app can do about a model: download and run one itself, or nothing. */
  const appModel = () => {
    const option = llamaOption([]);
    return { available: Boolean(option.available), text: option.text, open: () => cedarAskApp(SETUP_MODEL_PATH) };
  };

  const setup = { canAddModels, servers: modelServers, modelsAt, suggestedAmong, addFirstModel, appModel };

  // The admin token for the other Settings pages (MCP servers, Slack), memoryAdmin included.
  return { init, start, beforeSend, conversationChanged, setup, renderConnections, openConnection, unlockForm, lock, adminToken: () => adminToken() || memoryAdmin };
})();
