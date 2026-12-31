'use strict';

// The Settings dialog's frame: a left nav with one entry per page, each showing its current
// value, one page at a time on the right, and a footer with Save for the pages that have
// something to save. The nav is in the places a person would look, not one per subsystem: what
// Cedar can do, this computer, and what Cedar keeps and sends (what Cedar knows is a page of its
// own, knows.js); what only the person who runs the server changes sits under a last heading at
// the end. The pages themselves come from the other modules, which register here:
//
//   cedarSettingsShell.register({
//     id, label,            // one of the ids in GROUPS below, and the nav name
//     title, description,   // the page head
//     render(sectionEl),    // draw the page; called every time the dialog opens
//     summary() -> string | {text, kind} | null   the nav's second line (null: none yet, shows "…")
//     tag() -> string | null                      a small tag beside the name (the Server item)
//     actions() -> Node[] | null                  buttons for the page head (the Server page's Lock)
//     footer: boolean | () => boolean             whether the page saves through the footer
//     save() -> Promise                           what the footer's Save does
//   })
//
// Pages report their state with setDirty(id, count) and setStatus(id, text, kind), whose text the
// footer shows, with Save or without it, and call refresh(id) when their summary changed. A click
// on #settings-btn opens the dialog on the page last used in this session, or on the one named in
// the button's data-page (the inbox's "Change in Settings" asks for 'notify', the Google redirect
// for 'server', What Cedar knows for 'tools').
// While Cedar has no model, it opens on Models, since nothing else works until there is one.
//
// On a phone the dialog shows one thing at a time: the list of pages, each with its current
// value, or one page with a way back to the list. It opens on the list unless a page was asked for.
//
// A page with unsaved changes says so in the nav, and keeps them while another page is shown.
// Closing the dialog with changes unsaved asks first: the footer offers Save and Discard.

const cedarSettingsShell = (() => {
  const GROUPS = [
    { label: 'shell.group.does', pages: ['tools', 'skills', 'mcp', 'slack'] },
    { label: 'shell.group.here', pages: ['model', 'voice', 'pictures', 'iphone', 'shortcut', 'notify', 'language', 'expert'] },
    { label: 'shell.group.privacy', pages: ['security', 'egress', 'feedback'] },
    { label: 'shell.group.expert', pages: ['advanced', 'server'] },
  ];
  /** The page the dialog opens on when nothing asks for another. */
  const HOME = 'tools';
  const PAGE_KEY = 'cedar-chat-settings-page';

  const pages = new Map();
  const dirty = new Map();    // id -> 0 | n | true
  const notes = new Map();    // id -> { text, kind }
  let dialog = null;
  let navList = null;
  let navItems = new Map();   // id -> button
  let body = null;
  let titleEl = null;
  let descEl = null;
  let actsEl = null;
  let foot = null;
  let statusEl = null;
  let saveBtn = null;
  let discardBtn = null;
  /** True while the footer asks what to do with unsaved changes before the dialog closes. */
  let closing = false;
  let current = null;
  let saving = false;
  let bound = false;

  function el(tag, className, text) {
    const e = document.createElement(tag);
    if (className) e.className = className;
    if (text !== undefined) e.textContent = text;
    return e;
  }

  function sectionOf(id) {
    return dialog?.querySelector(`.settings-page[data-page="${id}"]`) || null;
  }

  function lastPage() {
    try { return sessionStorage.getItem(PAGE_KEY) || ''; } catch { return ''; }
  }

  function rememberPage(id) {
    try { sessionStorage.setItem(PAGE_KEY, id); } catch { /* then the next open starts at the first page */ }
  }

  // -- the nav -----------------------------------------------------------------------------------

  function navItem(page) {
    const b = el('button', 'settings-nav-item');
    b.type = 'button';
    b.dataset.page = page.id;
    const name = el('span', 'settings-nav-name', page.label);
    if (page.tag) name.append(el('span', 'settings-nav-tag'));
    b.append(name, el('span', 'settings-nav-value', '…'));
    b.addEventListener('click', () => go(page.id));
    return b;
  }

  function buildNav() {
    if (!navList) return;
    navList.textContent = '';
    navItems = new Map();
    for (const group of GROUPS) {
      const items = group.pages.map((id) => pages.get(id)).filter(Boolean);
      if (!items.length) continue;
      const section = el('div', 'settings-nav-group');
      section.setAttribute('role', 'group');
      const heading = el('div', 'settings-nav-heading', tr(group.label));
      heading.id = `settings-nav-${group.label.split('.').pop()}`;
      section.setAttribute('aria-labelledby', heading.id);
      section.append(heading);
      for (const page of items) {
        const item = navItem(page);
        navItems.set(page.id, item);
        section.append(item);
      }
      navList.append(section);
    }
  }

  /** Recompute one page's (or every page's) nav line, tag and head actions. */
  function refresh(id) {
    const ids = id ? [id] : [...pages.keys()];
    for (const pid of ids) {
      const page = pages.get(pid);
      const item = navItems.get(pid);
      if (!page || !item) continue;
      const value = item.querySelector('.settings-nav-value');
      if (value) {
        let s = null;
        if (dirty.get(pid)) s = { text: tr('shell.unsaved'), kind: 'unsaved' };
        else try { s = page.summary ? page.summary() : null; } catch { s = null; }
        const text = s && typeof s === 'object' ? s.text : s;
        const kind = s && typeof s === 'object' ? s.kind || '' : '';
        value.textContent = text ?? (page.tag ? '' : '…');
        value.className = `settings-nav-value${kind ? ` ${kind}` : ''}`;
      }
      const tagEl = item.querySelector('.settings-nav-tag');
      if (tagEl && page.tag) {
        const t = page.tag();
        // The tag is 'ADMIN' or 'UNLOCKED'; shown in the page's language.
        tagEl.textContent = t ? tr(`shell.tag.${t}`) : '';
        tagEl.classList.toggle('on', t === 'UNLOCKED');
      }
      if (pid === current) {
        renderActions(page);
        updateFoot();
      }
    }
  }

  function renderActions(page) {
    if (!actsEl) return;
    actsEl.textContent = '';
    const nodes = page.actions ? page.actions() : null;
    if (nodes?.length) actsEl.append(...nodes);
  }

  // -- pages -------------------------------------------------------------------------------------

  function go(id) {
    const page = pages.get(id) || pages.get(HOME);
    if (!page || !dialog) return;
    closing = false;
    show(page);
  }

  /** On a phone: 'list' shows the pages' names, 'page' the open one. Wider, both are always there. */
  function setView(view) {
    if (dialog) dialog.dataset.view = view;
  }

  const narrow = () => typeof matchMedia === 'function' && matchMedia('(max-width: 760px)').matches;

  function show(page) {
    setView('page');
    current = page.id;
    rememberPage(page.id);
    for (const section of dialog.querySelectorAll('.settings-page')) section.hidden = section.dataset.page !== page.id;
    for (const [pid, item] of navItems) {
      if (pid === page.id) item.setAttribute('aria-current', 'page');
      else item.removeAttribute('aria-current');
    }
    // On a phone the nav is one row that scrolls sideways: keep the open page's entry in view.
    navItems.get(page.id)?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    if (titleEl) titleEl.textContent = page.title || page.label;
    if (descEl) descEl.textContent = page.description || '';
    renderActions(page);
    if (body) body.scrollTop = 0;
    updateFoot();
  }

  function hasFooter(page) {
    if (!page) return false;
    return typeof page.footer === 'function' ? Boolean(page.footer()) : page.footer !== false;
  }

  function updateFoot() {
    if (!foot) return;
    const page = pages.get(current);
    const note = notes.get(current);
    // A page that saves nothing here still has its say: why what was entered on it was refused.
    foot.hidden = !hasFooter(page) && !note;
    if (foot.hidden) return;
    saveBtn.hidden = !hasFooter(page);
    const d = dirty.get(current) || 0;
    if (discardBtn) discardBtn.hidden = !closing || saving;
    let text = '';
    if (saving) text = tr('shell.saving');
    else if (closing && d) text = tr('shell.closeAsk');
    else if (d === true) text = tr('shell.unsaved');
    else if (typeof d === 'number' && d > 0) text = tr('shell.changes', { count: d });
    else if (statusEl?.dataset.saved === current) text = tr('shell.saved');
    const parts = [text, note?.text].filter(Boolean);
    statusEl.textContent = parts.join(' · ');
    statusEl.className = `cedar-set-status${note?.kind ? ` ${note.kind}` : ''}`;
    saveBtn.disabled = saving || !d;
  }

  function setDirty(id, count) {
    const was = Boolean(dirty.get(id));
    dirty.set(id, count === true ? true : Number(count) || 0);
    if (statusEl && count) delete statusEl.dataset.saved;
    if (was !== Boolean(dirty.get(id))) refresh(id);
    else if (id === current) updateFoot();
  }

  function setStatus(id, text, kind = '') {
    if (text) notes.set(id, { text, kind });
    else notes.delete(id);
    if (id === current) updateFoot();
  }

  async function save() {
    const page = pages.get(current);
    if (!page?.save || saving) return;
    saving = true;
    updateFoot();
    try {
      await page.save();
      dirty.set(page.id, 0);
      if (statusEl) statusEl.dataset.saved = page.id;
      refresh(page.id);
    } catch { /* the page reports it */ } finally {
      saving = false;
      updateFoot();
    }
    // Saved on the way out: go on closing, by way of the next page with changes if there is one.
    if (closing && !dirty.get(page.id)) requestClose();
  }

  // -- closing -----------------------------------------------------------------------------------

  function unsavedPages() {
    return [...pages.keys()].filter((id) => dirty.get(id));
  }

  /** Close the dialog, or, with changes unsaved, show their page and ask in its footer. */
  function requestClose() {
    if (!dialog?.open) return;
    const unsaved = unsavedPages();
    if (!unsaved.length) { closing = false; dialog.close(); return; }
    const page = pages.get(unsaved.includes(current) ? current : unsaved[0]);
    closing = true;
    show(page);
    saveBtn?.focus();
  }

  function discard() {
    for (const id of pages.keys()) dirty.set(id, 0);
    closing = false;
    dialog.close();
  }

  // -- opening -----------------------------------------------------------------------------------

  function open(pageId) {
    if (!dialog) return;
    if (statusEl) delete statusEl.dataset.saved;
    for (const id of pages.keys()) { dirty.set(id, 0); notes.delete(id); }
    if (!dialog.open) dialog.showModal();
    buildNav();
    const start = pages.has(pageId) ? pageId : needsModel() ? 'model' : pages.has(lastPage()) ? lastPage() : HOME;
    go(start);
    if (narrow() && start !== pageId && !needsModel()) setView('list');
    // Not the nav's scrolling list, which a browser would pick as the first thing to focus.
    navItems.get(current)?.focus();
    for (const page of pages.values()) {
      const section = sectionOf(page.id);
      if (section && page.render) {
        try { Promise.resolve(page.render(section)).then(() => refresh(page.id)).catch(() => {}); } catch { /* the page reports it */ }
      }
    }
    refresh();
  }

  /** Whether Cedar has no model, which leaves it unable to answer: the page to open on then. */
  function needsModel() {
    if (!pages.has('model') || typeof cedarModels === 'undefined') return false;
    try { return cedarModels.loaded() && !cedarModels.all().length; } catch { return false; }
  }

  function onNavKey(e) {
    if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
    const items = [...navItems.values()];
    const i = items.indexOf(document.activeElement);
    if (i < 0) return;
    e.preventDefault();
    const next = items[(i + (e.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length];
    next.focus();
  }

  function bind() {
    dialog = document.getElementById('settings-dialog');
    const openBtn = document.getElementById('settings-btn');
    if (!dialog || !openBtn) return;
    navList = dialog.querySelector('#settings-nav');
    body = dialog.querySelector('#settings-body');
    titleEl = dialog.querySelector('#settings-page-title');
    descEl = dialog.querySelector('#settings-page-desc');
    actsEl = dialog.querySelector('#settings-page-acts');
    foot = dialog.querySelector('#settings-foot');
    statusEl = dialog.querySelector('#settings-status');
    saveBtn = dialog.querySelector('#settings-save');
    openBtn.addEventListener('click', () => {
      const wanted = openBtn.dataset.page || '';
      delete openBtn.dataset.page;
      open(wanted);
    });
    discardBtn = dialog.querySelector('#settings-discard');
    dialog.querySelector('#settings-back')?.addEventListener('click', () => {
      closing = false;
      updateFoot();
      setView('list');
      navItems.get(current)?.focus();
    });
    dialog.querySelector('#settings-close')?.addEventListener('click', requestClose);
    // Escape closes the dialog too.
    dialog.addEventListener('cancel', (e) => {
      if (!unsavedPages().length) return;
      e.preventDefault();
      requestClose();
    });
    dialog.addEventListener('close', () => { closing = false; });
    saveBtn?.addEventListener('click', save);
    discardBtn?.addEventListener('click', discard);
    dialog.querySelector('.settings-nav')?.addEventListener('keydown', onNavKey);
    document.addEventListener('cedar-models-changed', () => { if (dialog.open) refresh(); });
    bound = true;
    buildNav();
  }

  /**
   * A note for a page that can't be used yet: `plain` says so to whoever is reading, and `how`,
   * the part with the variable to set, is folded away for whoever runs the server.
   */
  function ownerNote(plain, how) {
    const wrap = el('div', 'settings-owner-note');
    wrap.append(el('p', 'cedar-set-note', plain));
    if (how) {
      const fold = el('details');
      fold.append(el('summary', '', tr('shell.ownerHow')), el('p', 'cedar-set-note', how));
      wrap.append(fold);
    }
    return wrap;
  }

  function register(page) {
    if (!page?.id) return;
    pages.set(page.id, page);
    if (bound) buildNav();
  }

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', bind);
  else bind();

  return { register, go, open, refresh, setDirty, setStatus, ownerNote, isOpen: () => Boolean(dialog?.open), current: () => current };
})();
