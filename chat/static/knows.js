'use strict';

// What Cedar knows, shared by every UI: one page, drawn over the chat and addressed by the hash
// like the Agents and Actions pages (it uses their shell and classes, agents.css):
//
//   #/knows            Memory: the profile and the memories, by kind (memory.js)
//   #/knows/graph      Graph: the same memories as a network, as large as the window (memory.js
//                      with memory-graph.js)
//   #/knows/records    Records: the data sets Cedar keeps (records.js)
//   #/knows/contribute Contribute: giving conversations to a training corpus, its one-time
//                      choices and the receipts (contrib-view.js)
//
// It is reached from the top bar (beside Settings), the home screen's rail, the conversations
// drawer and the Mac app's menu. Each app asks cedarKnows.route() in its router, beside
// cedarAgents.route(), which says whether the hash was one of the above. The pages report what
// went wrong through cedarKnows.notice(text), and send the person to Settings → Tools with
// cedarKnows.openTools() when memory or records are switched off there.

const cedarKnows = (() => {
  const TABS = [
    { id: '', key: 'memory.title' },
    { id: 'graph', key: 'memory.view.graph' },
    { id: 'records', key: 'records.title' },
    { id: 'contribute', key: 'contrib.settings.title' },
  ];
  const DESCRIPTIONS = { '': 'memory.description', graph: 'memory.description', records: 'records.description', contribute: 'contrib.settings.description' };
  const BACK = '<svg viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" stroke="none" d="M8.58 13.43 14.01 18.86 11.98 20.88 3.12 12.02 12.02 3.12 14.05 5.14 8.58 10.6H20.88V13.43Z"/></svg>';

  let page = null;      // { root, wrap, tabs, note, desc, body } once built
  let lastChat = '';    // the hash to go back to

  function el(tag, className, text) {
    const e = document.createElement(tag);
    if (className) e.className = className;
    if (text !== undefined) e.textContent = text;
    return e;
  }

  const ownHash = (hash) => /^#\/(knows|agents|actions)(\/|\?|$)/.test(hash || '');

  /** Back to the chat that was open (or a new one). */
  function leave() {
    location.hash = lastChat && !ownHash(lastChat) ? lastChat : '#/';
  }

  function build() {
    const root = el('section', 'cedar-ag-page cedar-knows-page');
    root.id = 'knows-page';
    root.hidden = true;
    root.setAttribute('aria-labelledby', 'knows-page-title');
    const wrap = el('div', 'cedar-ag-wrap cedar-knows-wrap');
    const top = el('div', 'cedar-ag-top');
    const back = el('button', 'cedar-ag-back');
    back.type = 'button';
    back.innerHTML = BACK;
    back.append(el('span', '', tr('actions.back')));
    back.addEventListener('click', leave);
    top.append(back);
    const head = el('div', 'cedar-ag-head');
    const h1 = el('h1', '', tr('v3.nav.memory'));
    h1.id = 'knows-page-title';
    head.append(h1);
    const desc = el('p', 'cedar-set-note cedar-knows-desc');
    const tabs = el('nav', 'cedar-ag-tabs');
    tabs.setAttribute('aria-label', tr('v3.nav.memory'));
    for (const tab of TABS) {
      const a = el('a', 'cedar-ag-tab', tr(tab.key));
      a.href = tab.id ? `#/knows/${tab.id}` : '#/knows';
      a.dataset.tab = tab.id;
      tabs.append(a);
    }
    const note = el('p', 'cedar-set-error');
    note.setAttribute('role', 'alert');
    note.hidden = true;
    const body = el('section', 'settings-page cedar-knows-body');
    wrap.append(top, head, desc, tabs, note, body);
    root.append(wrap);
    root.addEventListener('keydown', (e) => { if (e.key === 'Escape' && !e.defaultPrevented && !document.querySelector('dialog[open]')) leave(); });
    document.body.append(root);
    return { root, wrap, tabs, note, desc, body };
  }

  /**
   * Handle the hash if it is one of the page's, and say whether it was. Each app's router asks
   * this, and shows its own view only when none of the pages took the hash.
   */
  function route() {
    const m = location.hash.match(/^#\/knows(?:\/(graph|records|contribute))?\/?$/);
    if (!m) {
      if (page) page.root.hidden = true;
      if (!ownHash(location.hash)) lastChat = location.hash;
      return false;
    }
    const tab = m[1] || '';
    page ??= build();
    page.root.hidden = false;
    page.root.scrollTop = 0;
    page.note.hidden = true;
    page.wrap.classList.toggle('wide', tab === 'graph');
    // The graph gets the room the description would take; its own note says how to read it.
    page.desc.textContent = tr(DESCRIPTIONS[tab]);
    page.desc.hidden = tab === 'graph';
    for (const a of page.tabs.children) {
      if (a.dataset.tab === tab) a.setAttribute('aria-current', 'page');
      else a.removeAttribute('aria-current');
    }
    // A new section each time, so a slow answer for the tab just left draws nowhere.
    const body = el('section', 'settings-page cedar-knows-body');
    page.body.replaceWith(body);
    page.body = body;
    if (tab === 'records') cedarRecordsPage.render(body);
    else if (tab === 'contribute') cedarContrib.renderSettings(body);
    else cedarMemoryPage.render(body, { graph: tab === 'graph' });
    return true;
  }

  /** Something the page couldn't do; shown above it until the next tab is opened. */
  function notice(text) {
    if (!page) return;
    page.note.textContent = text;
    page.note.hidden = !text;
  }

  /** Settings → Tools, where memory and records are switched on, over this page. */
  function openTools() {
    const open = document.getElementById('settings-btn');
    if (!open) return;
    open.dataset.page = 'tools';
    open.click();
  }

  return { route, notice, openTools };
})();
