'use strict';

// What Cedar knows → Memory and Graph (knows.js): what Cedar remembers about the user across conversations (cedar's
// `/v1/memory`, through `/api/memory`). At the top, the profile: the short summary of the user
// that Cedar reads before every conversation, written by its background pass unless the user
// writes it themselves. Below, the memories by kind: facts, preferences and standing
// instructions the user stated (each with the words it was taken from and the conversation it
// came from), what past conversations were about, and ways of working that went well; and the
// archive, where superseded, expired and forgotten memories stay until deleted. Each row can be
// pinned (always shown to Cedar), archived or restored, and removed for good. The Graph view
// draws the same memories as a network (`/api/memory/graph`, with memory-graph.js, when that is
// loaded): what came from one conversation, shares a topic, was used together or replaced
// another, with the chosen memory and what it is linked to in a panel over the picture. knows.js
// hands it a section to draw in: cedarMemoryPage.render(section, { graph }), the lists or the graph.

const cedarMemoryPage = (() => {
  let data = null;      // the last GET /api/memory: { supported, items, profile, limits }
  let tools = undefined; // the saved default tool selection (null: every group)
  let view = 'about';    // 'about' | 'episodes' | 'procedures' | 'archived'
  let showGraph = false; // the Graph tab instead of the lists
  let graph = null;      // the last GET /api/memory/graph, in the graph view
  let graphArchived = false; // whether the graph includes the archive
  let graphSelected = null;  // the id of the memory chosen in the graph

  const VIEWS = {
    about: { kinds: ['fact', 'preference', 'instruction', 'temporary'], archived: false },
    episodes: { kinds: ['episode'], archived: false },
    procedures: { kinds: ['procedure'], archived: false },
    archived: { kinds: [], archived: true },
  };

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

  async function api(method, path, body) {
    const headers = {};
    try {
      const token = localStorage.getItem('cedar-chat-token');
      if (token) headers.Authorization = `Bearer ${token}`;
    } catch { /* no saved token: the server may not need one */ }
    if (body !== undefined) headers['Content-Type'] = 'application/json';
    const res = await fetch(`/api${path}`, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
    if (res.status === 204) return null;
    const json = await res.json().catch(() => null);
    if (!res.ok) throw new Error(json?.error?.message || tr('memory.requestFailed', { status: String(res.status) }));
    return json;
  }

  function when(iso) {
    if (!iso) return '';
    return new Date(iso).toLocaleDateString(cedarI18n.locale, { day: 'numeric', month: 'short', year: 'numeric' });
  }

  /** Whether the saved tool selection leaves the memory group out, so new conversations don't use it. */
  function offInTools() {
    return Array.isArray(tools) && !tools.includes('*') && !tools.includes('memory');
  }

  /** Where a memory came from: a link to its conversation, or why there is none. */
  function source(item) {
    if (item.conversation_id) {
      const a = el('a', 'settings-link', item.title || tr('memory.untitled'));
      a.href = `#/c/${item.conversation_id}`;
      return a;
    }
    if (item.source === 'consolidation') return el('span', '', tr('memory.fromConsolidation'));
    // No run: added by hand, or its run was deleted with its conversation.
    return el('span', '', item.run_id ? tr('memory.fromElsewhere') : tr('memory.noSource'));
  }

  function fail(err) {
    cedarKnows.notice(err.message);
  }

  async function change(item, body, section) {
    try {
      const updated = await api('PATCH', `/memory/${encodeURIComponent(item.id)}`, body);
      Object.assign(item, updated);
    } catch (err) {
      fail(err);
    }
    await reload(section);
  }

  function row(item, section) {
    const r = el('div', 'cedar-set-integration');
    const main = el('div', 'cedar-set-integration-main');
    const head = el('span', '');
    head.append(el('span', 'cedar-set-badge', tr(`memory.kind.${item.kind}`)), ' ');
    if (item.pinned) head.append(el('span', 'cedar-set-badge', tr('memory.pinned')), ' ');
    head.append(item.text);
    main.append(head);
    if (item.support && item.support !== item.text) {
      main.append(el('small', '', tr('memory.said', { quote: item.support })));
    }
    if (item.kind === 'procedure' && item.meta?.pitfall) main.append(el('small', '', tr('memory.pitfall', { text: item.meta.pitfall })));
    if (item.kind === 'episode' && item.meta?.outcome && item.meta.outcome !== 'completed') {
      main.append(el('small', '', tr('memory.outcome', { outcome: item.meta.outcome })));
    }
    const sub = el('small', '');
    const bits = [when(item.valid_from || item.created_at)];
    if (item.valid_until) bits.push(tr('memory.until', { date: when(item.valid_until) }));
    if (item.superseded_by) bits.push(tr('memory.superseded'));
    else if (item.archived_at) bits.push(tr('memory.archivedOn', { date: when(item.archived_at) }));
    if (item.recall_count) bits.push(tr('memory.used', { count: item.recall_count }));
    sub.append(`${bits.join(' · ')} · `, source(item));
    main.append(sub);
    const side = el('div', 'cedar-set-integration-side');
    const aboutUser = !['episode', 'procedure'].includes(item.kind);
    const active = !item.archived_at && !item.superseded_by;
    if (active && aboutUser) {
      side.append(button(item.pinned ? tr('memory.unpin') : tr('memory.pin'), () => change(item, { pinned: !item.pinned }, section)));
    }
    if (active) side.append(button(tr('memory.archive'), () => change(item, { archived: true }, section)));
    else if (!item.superseded_by) side.append(button(tr('memory.restore'), () => change(item, { archived: false }, section)));
    side.append(button(tr('memory.remove'), async (e) => {
      e.currentTarget.disabled = true;
      try {
        await api('DELETE', `/memory/${encodeURIComponent(item.id)}`);
      } catch (err) {
        fail(err);
      }
      await reload(section);
    }));
    r.append(main, side);
    return r;
  }

  async function forgetAll(section) {
    const count = data?.items?.length || 0;
    if (!count && !data?.profile) return;
    if (!(await cedarConfirm(tr('memory.confirmForgetAll', { count }), { ok: tr('memory.forgetAll') }))) return;
    try {
      await api('DELETE', '/memory');
    } catch (err) {
      fail(err);
    }
    await reload(section);
  }

  async function exportAll() {
    try {
      const all = await api('GET', '/memory/export');
      const blob = new Blob([JSON.stringify(all, null, 2)], { type: 'application/json' });
      const a = document.createElement('a');
      a.href = URL.createObjectURL(blob);
      a.download = `cedar-memory-${new Date().toISOString().slice(0, 10)}.json`;
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 1000);
    } catch (err) {
      fail(err);
    }
  }

  function profileBlock(section) {
    const block = el('div', 'cedar-set-block');
    const head = el('div', 'cedar-set-block-head');
    head.append(el('span', 'settings-eyebrow', tr('memory.profile')));
    block.append(head);
    const profile = data.profile;
    const area = el('textarea', 'settings-input');
    area.rows = 4;
    area.placeholder = tr('memory.profilePlaceholder');
    area.value = profile?.text || '';
    area.maxLength = data.limits?.max_profile_chars || 1600;
    const note = el('p', 'cedar-set-note', profile
      ? (profile.user_edited ? tr('memory.profileByYou', { date: when(profile.updated_at) }) : tr('memory.profileByCedar', { date: when(profile.updated_at) }))
      : tr('memory.profileNone'));
    const actions = el('div', 'cedar-set-block-head');
    const save = button(tr('memory.saveProfile'), async () => {
      save.disabled = true;
      try {
        await api('PUT', '/memory/profile', { text: area.value });
      } catch (err) {
        fail(err);
      }
      await reload(section);
    }, 'settings-ghost');
    save.disabled = true;
    area.addEventListener('input', () => { save.disabled = area.value === (profile?.text || ''); });
    actions.append(note, save);
    block.append(area, actions);
    return block;
  }

  /** The graph view: the picture, then the chosen memory and what it is linked to. */
  function graphParts(section) {
    const parts = [];
    const head = el('div', 'cedar-set-block-head');
    head.append(el('span', 'settings-eyebrow', graph?.supported
      ? tr('memory.graph.count', { nodes: graph.nodes.length, edges: graph.edges.length })
      : tr('memory.view.graph')));
    const archive = el('label', 'cedar-set-note');
    const box = el('input');
    box.type = 'checkbox';
    box.checked = graphArchived;
    box.addEventListener('change', () => { graphArchived = box.checked; reload(section); });
    archive.append(box, ' ', tr('memory.graph.includeArchive'));
    if (graph?.supported) head.append(archive);
    parts.push(head);
    if (!graph?.supported) {
      parts.push(el('p', 'cedar-set-note', tr('memory.graph.unsupported')));
      return parts;
    }
    if (!graph.nodes.length) {
      parts.push(el('p', 'cedar-set-note', tr('memory.graph.empty')));
      return parts;
    }
    parts.push(el('p', 'cedar-set-note', tr('memory.graph.intro')));
    if (graph.left_out) parts.push(el('p', 'cedar-set-note', tr('memory.graph.leftOut', { count: graph.nodes.length, total: graph.total })));
    // The chosen memory and what it is linked to float over the picture's corner; nothing shows until one is chosen.
    const detail = el('div', 'cedar-mgraph cedar-knows-detail');
    const choose = (id) => {
      graphSelected = id;
      draw(section);
    };
    const close = button('×', () => choose(null), 'settings-ghost cedar-knows-detail-close');
    close.setAttribute('aria-label', tr('settings.close'));
    const showDetail = () => {
      const item = graph.nodes.find((n) => n.id === graphSelected);
      detail.hidden = !item;
      if (!item) {
        detail.replaceChildren();
        return;
      }
      const list = el('div', 'cedar-set-models');
      list.append(row(item, section));
      const linked = cedarMemoryGraph.links(graph, item.id);
      if (!linked.length) {
        detail.replaceChildren(close, list, el('p', 'cedar-set-note', tr('memory.graph.noLinks')));
        return;
      }
      const links = el('ul', 'cedar-mgraph-links');
      for (const { node, reasons } of linked) {
        const b = button('', () => choose(node.id), 'cedar-mgraph-link');
        const group = node.kind === 'episode' ? 'episodes' : node.kind === 'procedure' ? 'procedures' : 'about';
        const mark = el('span', `cedar-set-badge g-${group}`, tr(`memory.kind.${node.kind}`));
        b.append(mark, el('span', 'what', node.text), el('span', 'why', reasons.join(' · ')));
        const li = el('li');
        li.append(b);
        links.append(li);
      }
      detail.replaceChildren(close, list, el('span', 'settings-eyebrow', tr('memory.graph.linkedTo', { count: linked.length })), links);
    };
    // The picture takes the full width; the chosen memory sits over it.
    const split = el('div', 'cedar-knows-graph');
    const picture = cedarMemoryGraph.element(graph, {
      selected: graphSelected,
      onSelect: (id) => { graphSelected = id; showDetail(); },
    });
    (picture.querySelector('.cedar-mgraph-stage') || picture).append(detail);
    split.append(picture);
    showDetail();
    parts.push(split);
    return parts;
  }

  function draw(section) {
    if (!data) return;
    if (!data.supported) {
      section.replaceChildren(el('p', 'cedar-set-note', tr('memory.unsupported')));
      return;
    }
    const parts = [];
    if (offInTools()) {
      const warn = el('p', 'cedar-set-warn', tr('memory.offInTools'));
      warn.append(' ', button(tr('memory.openTools'), () => cedarKnows.openTools(), 'settings-link'));
      parts.push(warn);
    }
    if (showGraph) {
      if (typeof cedarMemoryGraph === 'undefined') return;
      const block = el('div', 'cedar-set-block');
      block.append(...graphParts(section));
      parts.push(block, el('p', 'cedar-set-note', tr('memory.privacy')));
      section.replaceChildren(...parts);
      return;
    }
    parts.push(profileBlock(section));

    const block = el('div', 'cedar-set-block');
    const tabs = el('div', 'cedar-set-block-head');
    const chips = el('div', '');
    for (const id of Object.keys(VIEWS)) {
      const chip = button(tr(`memory.view.${id}`), () => { view = id; reload(section); }, 'settings-ghost');
      if (id === view) chip.setAttribute('aria-pressed', 'true');
      chips.append(chip, ' ');
    }
    const actions = el('div', '');
    actions.append(button(tr('memory.export'), exportAll, 'settings-ghost'), ' ', button(tr('memory.forgetAll'), () => forgetAll(section), 'settings-ghost'));
    tabs.append(chips, actions);
    block.append(tabs);
    const head = el('div', 'cedar-set-block-head');
    head.append(el('span', 'settings-eyebrow', tr('memory.count', { count: data.items.length })));
    block.append(head);
    if (data.items.length) {
      const list = el('div', 'cedar-set-models');
      // Newest first here; the agent reads them oldest first.
      for (const item of [...data.items].reverse()) list.append(row(item, section));
      block.append(list);
    } else {
      block.append(el('p', 'cedar-set-note', tr(view === 'about' ? 'memory.empty' : `memory.empty.${view}`)));
    }
    parts.push(block, el('p', 'cedar-set-note', tr('memory.privacy')));
    section.replaceChildren(...parts);
  }

  async function reload(section) {
    // The graph lists nothing itself; it keeps the rows about the user, which say whether memory is supported.
    const v = showGraph ? VIEWS.about : VIEWS[view] || VIEWS.about;
    const params = new URLSearchParams();
    if (v.kinds.length) params.set('kind', v.kinds.join(','));
    if (v.archived) params.set('archived', 'true');
    try {
      const [memory, prefs, net] = await Promise.all([
        api('GET', `/memory?${params}`),
        api('GET', '/settings').catch(() => null),
        // A chat server from before the graph has no such route.
        showGraph ? api('GET', `/memory/graph${graphArchived ? '?archived=true' : ''}`).catch(() => ({ supported: false })) : null,
      ]);
      graph = net;
      data = memory;
      tools = prefs ? prefs.tools : undefined;
    } catch (err) {
      section.replaceChildren(el('p', 'cedar-set-error', tr('memory.loadFailed', { error: err.message })));
      return;
    }
    draw(section);
  }

  /** Draw the lists, or with `graph` the network, into `section`. */
  async function render(section, opts = {}) {
    showGraph = Boolean(opts.graph);
    if (!data) section.replaceChildren(el('p', 'cedar-set-note', tr('memory.loading')));
    await reload(section);
  }

  return { render };
})();
