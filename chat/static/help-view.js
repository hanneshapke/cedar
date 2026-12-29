'use strict';

// A setting the model pointed to (cedar's `cedar_help` tool, called with `set_up`), shared by
// every UI. The tool changes nothing; its result is a JSON object, {"setup": {"feature",
// "state"?, "one_click"?, ...}, "note"}, and this draws it as a card with a button that opens the
// page of Settings where the feature is set up. For the three models cedar can run on its own
// computer (voice input, reading aloud, pictures) the card asks the server how it stands, and
// while it is off there offers to turn it on: the same request the page's own button makes,
// with the same rights. Nothing is changed or downloaded before a button is pressed.
//
//   cedarHelp.init({ api, toast, authHeaders })           the app's /api client and its notices
//   cedarHelp.parse(output) -> spec | null                the validated result, or null
//   cedarHelp.element(spec)                               the card
//
// Everything in the result came from the model's call, so only the feature's id is used, and
// only one this file knows; the card's text is the app's own.

const cedarHelp = (() => {
  const ADMIN_KEY = 'cedar-chat-admin';
  const POLL_MS = 2000;
  let deps = null;

  // Where each feature is set up: a page of the Settings dialog (`page`, with its name's key),
  // or a page of the app (`hash`). `api` is where the three local models are chosen.
  const FEATURES = {
    voice_input: { page: 'voice', label: 'voice.label', api: '/voice', half: 'in' },
    read_aloud: { page: 'voice', label: 'voice.label', api: '/tts', half: 'out' },
    pictures: { page: 'pictures', label: 'pictures.label', api: '/images' },
    web_search: { page: 'tools', label: 'settings.tools.title' },
    google: { page: 'tools', label: 'settings.tools.title' },
    slack: { page: 'slack', label: 'slack.label' },
    mcp: { page: 'mcp', label: 'shell.page.mcp' },
    skills: { page: 'skills', label: 'skills.title' },
    models: { page: 'model', label: 'settings.model.title' },
    memory: { hash: '#/knows', label: 'v3.nav.memory' },
    agents: { hash: '#/agents', label: 'agents.title' },
    actions: { hash: '#/actions', label: 'actions.title' },
    phone: { page: 'iphone', label: 'pairing.label' },
    notifications: { page: 'notify', label: 'notify.title' },
    encryption: { page: 'security', label: 'lock.label' },
    language: { page: 'language', label: 'language.title' },
  };

  function el(tag, className, text) {
    const e = document.createElement(tag);
    if (className) e.className = className;
    if (text !== undefined) e.textContent = text;
    return e;
  }

  /** The feature in a `cedar_help` result that asks for a card, or null if `output` has none. */
  function parse(output) {
    let data;
    try { data = JSON.parse(output); } catch { return null; }
    const id = data?.setup?.feature;
    if (typeof id !== 'string' || !Object.hasOwn(FEATURES, id)) return null;
    const state = ['on', 'off', 'installing'].includes(data.setup.state) ? data.setup.state : '';
    return { id, state, ...FEATURES[id] };
  }

  function megabytes(bytes) {
    return cedarI18n.number(Math.round(bytes / 1e6), { useGrouping: false });
  }

  /** A call about one of the local models: with the admin token, where the page has one. */
  async function call(method, path, body) {
    const headers = { ...(deps.authHeaders ? deps.authHeaders() : {}) };
    let admin = '';
    try { admin = sessionStorage.getItem(ADMIN_KEY) || ''; } catch { /* then without it */ }
    if (method !== 'GET' && admin) headers['X-Admin-Token'] = admin;
    if (body !== undefined) headers['Content-Type'] = 'application/json';
    const res = await fetch(`/api${path}`, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
    const data = await res.json().catch(() => null);
    if (!res.ok) throw new Error(data?.error?.message || tr('help.failed'));
    return data;
  }

  /** Opens the place the feature is set up in. */
  function open(spec) {
    if (spec.hash) { location.hash = spec.hash; return; }
    if (typeof cedarSettingsShell === 'undefined') return;
    cedarSettingsShell.open(spec.page);
    // Voice has two halves on one page.
    if (spec.half && typeof cedarVoice !== 'undefined') cedarVoice.openPage(spec.half);
  }

  /** Has the modules that show the feature elsewhere (the microphone, Read aloud) look again. */
  function settled(spec) {
    if (spec.api === '/voice' && typeof cedarVoice !== 'undefined') cedarVoice.refresh();
    if (spec.api === '/tts' && typeof cedarTts !== 'undefined') cedarTts.refresh();
    if (spec.api === '/images' && typeof cedarPictures !== 'undefined') cedarPictures.refresh?.();
    if (typeof cedarSettingsShell !== 'undefined') cedarSettingsShell.refresh(spec.page);
  }

  /**
   * How a local model stands, from what the server says about it: { state: 'on' | 'off' |
   * 'installing' | 'failed' | 'unsupported', here, download, got, total, error }. `here` is
   * whether this computer can run it; `download` is what turning it on would fetch, in bytes.
   */
  function standing(status) {
    const local = status?.local || status || {};
    const mode = status?.mode || (status?.enabled ? 'local' : 'off');
    if (mode === 'remote' && status?.remote) return { state: 'on', here: local.state !== 'unsupported' };
    const here = local.state !== 'unsupported' && local.state !== undefined;
    if (mode !== 'local') return { state: here ? 'off' : 'unsupported', here, download: local.installed || local.custom ? 0 : local.download_bytes || 0 };
    const state = local.state === 'ready' ? 'on' : ['installing', 'failed'].includes(local.state) ? local.state : 'off';
    return { state, here, got: local.got || 0, total: local.total || 0, error: local.error || status?.error || '', download: local.installed || local.custom ? 0 : local.download_bytes || 0 };
  }

  function element(spec) {
    const card = el('div', 'cedar-help');
    card.dataset.feature = spec.id;
    const head = el('div', 'cedar-help-head');
    const badge = el('span', 'cedar-help-state');
    head.append(el('b', '', tr(`help.feature.${spec.id}`)), badge);
    const note = el('p', 'cedar-help-note');
    const foot = el('div', 'cedar-help-foot');
    card.append(head, note, foot);
    let timer = null;

    const openBtn = (primary) => {
      const b = el('button', primary ? 'primary' : 'copy-btn', tr('help.open', { page: tr(spec.label) }));
      b.type = 'button';
      b.addEventListener('click', () => open(spec));
      return b;
    };

    const draw = (now) => {
      clearTimeout(timer);
      const state = now?.state || spec.state;
      badge.textContent = ['on', 'off', 'installing', 'failed'].includes(state) ? tr(`help.state.${state}`) : '';
      badge.hidden = !badge.textContent;
      badge.dataset.state = state || '';
      card.classList.toggle('settled', state === 'on');
      foot.textContent = '';
      note.textContent = '';
      if (now?.state === 'installing') {
        note.textContent = now.total ? tr('help.downloading', { got: megabytes(now.got), total: megabytes(now.total) }) : tr('help.state.installing');
        timer = setTimeout(load, POLL_MS);
      } else if (now?.state === 'failed') {
        note.textContent = tr('help.installFailed', { error: now.error });
      } else if (now?.state === 'unsupported') {
        note.textContent = tr('help.unsupported');
      } else if (now?.state === 'off' && now.here) {
        note.textContent = tr('help.note.local');
        const turnOn = el('button', 'primary', now.download ? tr('help.turnOnDownload', { size: megabytes(now.download) }) : tr('help.turnOn'));
        turnOn.type = 'button';
        turnOn.addEventListener('click', async () => {
          for (const b of foot.querySelectorAll('button')) b.disabled = true;
          try {
            const next = await call('PUT', spec.api, { mode: 'local' });
            settled(spec);
            draw(standing(next));
          } catch (e) {
            deps.toast(e.message || tr('help.failed'));
            load();
          }
        });
        foot.append(turnOn);
      } else if (state !== 'on') {
        note.textContent = tr('help.note');
      }
      note.hidden = !note.textContent;
      foot.append(openBtn(!foot.childElementCount && state !== 'on'));
    };

    // The three local models: what the card offers follows how they stand now, not how they
    // stood when the model asked.
    async function load() {
      if (!card.isConnected && timer !== null) return;   // the conversation was left
      let now = null;
      try { now = standing(await call('GET', spec.api)); } catch { /* then as the tool said */ }
      const was = badge.dataset.state;
      draw(now);
      if (was === 'installing' && now?.state === 'on') settled(spec);
    }

    draw(null);
    if (spec.api && deps) load();
    return card;
  }

  function init(helpers) {
    deps = helpers;
  }

  return { init, parse, element, standing };
})();
