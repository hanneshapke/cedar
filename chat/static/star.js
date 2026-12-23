'use strict';

// Starred conversations, shared by every UI. Two pieces:
//
//   - A star button (every `[data-star-toggle]` the page has) that stars or unstars the open
//     conversation, a chat or a scheduled run alike (PUT / DELETE /api/conversations/{id}/star).
//   - The "Starred" list in the conversations sidebar, drawn into each `[data-starred]` mount
//     (GET /api/starred). Stars live on the server, so the list is the same in every browser, the
//     desktop app and the iOS app; it is reloaded when the page comes back into view, and every
//     minute while it is in view, to pick up stars set elsewhere.
//
// Each app hands over its own helpers through cedarStar.init(), calls cedarStar.start() once the
// access token is known, and cedarStar.setCurrent(conversation) whenever the open conversation
// changes or is renamed:
//
//   api(method, path, body) -> Promise<json>   the app's /api client (sends the access token)
//   toast(message)                             a short notice
//   onOpen()                                   optional: a link in the list was clicked (close a drawer)

const cedarStar = (() => {
  const REFRESH_MS = 60_000;
  const STAR = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 3.5l2.6 5.3 5.9.9-4.2 4.1 1 5.8L12 16.9l-5.3 2.7 1-5.8-4.2-4.1 5.9-.9z"/></svg>';
  const CLOCK = '<svg viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" stroke="none" d="M15.08 16.99 17.01 15.08 13.39 11.43V6.94H10.65V12.56ZM12 22.88Q9.74 22.88 7.75 22.03Q5.76 21.18 4.29 19.71Q2.82 18.24 1.97 16.25Q1.12 14.26 1.12 12Q1.12 9.73 1.97 7.74Q2.83 5.75 4.3 4.28Q5.77 2.8 7.76 1.96Q9.74 1.12 12 1.12Q14.27 1.12 16.26 1.96Q18.25 2.8 19.72 4.28Q21.2 5.75 22.04 7.74Q22.88 9.74 22.88 12Q22.88 14.27 22.04 16.25Q21.2 18.23 19.72 19.7Q18.25 21.17 16.26 22.03Q14.27 22.88 12 22.88Z"/></svg>';

  let deps = null;
  let starred = [];      // GET /starred, as last loaded
  let current = null;    // the open conversation, as the app last handed it over
  let started = false;
  let request = 0;       // bumped on every load so a slow fetch can't overwrite a newer list
  let timer = null;

  function el(tag, className, text) {
    const e = document.createElement(tag);
    if (className) e.className = className;
    if (text !== undefined) e.textContent = text;
    return e;
  }

  function isStarred(id) {
    return starred.some((c) => c.id === id);
  }

  function title(c) {
    return c.title || tr('star.newChat');
  }

  // -- the sidebar list --------------------------------------------------------------------------

  /** Draw the starred conversations into every sidebar mount (`[data-starred]`); hidden when there are none. */
  function renderSide() {
    for (const mount of document.querySelectorAll('[data-starred]')) {
      mount.hidden = !starred.length;
      const count = mount.querySelector('.cedar-star-count');
      if (count) count.textContent = String(starred.length);
      const list = mount.querySelector('.cedar-star-links');
      if (!list) continue;
      list.textContent = '';
      for (const c of starred) {
        const link = el('a', 'cedar-star-link');
        link.href = `#/c/${c.id}`;
        link.classList.toggle('active', current?.id === c.id);
        link.classList.toggle('is-unread', Boolean(c.unread));
        link.title = c.schedule_title ? tr('star.scheduledBy', { title: title(c), schedule: c.schedule_title }) : title(c);
        const name = el('span', 'cedar-star-link-name');
        // A scheduled run gets the clock the schedule list uses, so the two kinds are told apart.
        name.insertAdjacentHTML('beforeend', c.schedule_id ? CLOCK : STAR);
        name.append(el('span', 'cedar-star-link-title', title(c)));
        link.append(name);
        if (c.needs_answer) link.append(el('span', 'cedar-star-link-note', tr('star.needsAnswer')));
        else if (c.unread) link.append(el('span', 'cedar-star-link-dot'));
        link.addEventListener('click', () => deps.onOpen?.());
        list.append(link);
      }
    }
  }

  async function load() {
    const mine = ++request;
    try {
      const res = await deps.api('GET', '/starred');
      if (mine !== request) return;
      starred = res.conversations || [];
    } catch {
      return; // keep the last list; the next refresh tries again
    }
    render();
  }

  // -- the star button ---------------------------------------------------------------------------

  function renderButtons() {
    const on = Boolean(current && isStarred(current.id));
    for (const b of document.querySelectorAll('[data-star-toggle]')) {
      b.hidden = !current;
      b.classList.add('cedar-star-btn');
      b.setAttribute('aria-pressed', String(on));
      const label = on ? tr('star.unstarLabel') : tr('star.starLabel');
      b.setAttribute('aria-label', label);
      b.title = on ? tr('star.starredTitle') : tr('star.starTitle');
      const lbl = b.querySelector('.lbl');
      if (lbl) lbl.textContent = on ? tr('star.starred') : tr('star.star');
    }
  }

  function render() {
    renderSide();
    renderButtons();
  }

  async function toggle(button) {
    if (!current) return;
    const c = current;
    const on = !isStarred(c.id);
    // Shown at once; put back if the server refuses.
    const before = starred;
    starred = on ? [{ ...c, starred_at: new Date().toISOString(), schedule_title: null }, ...starred] : starred.filter((x) => x.id !== c.id);
    render();
    button.disabled = true;
    try {
      await deps.api(on ? 'PUT' : 'DELETE', `/conversations/${c.id}/star`);
      deps.toast(on ? tr('star.added') : tr('star.removed'));
      load(); // for the schedule's title, and anything starred elsewhere in the meantime
    } catch (e) {
      starred = before;
      render();
      deps.toast(e.message || tr('star.failed'));
    } finally {
      button.disabled = false;
    }
  }

  // -- wiring ------------------------------------------------------------------------------------

  function bind() {
    for (const b of document.querySelectorAll('[data-star-toggle]')) {
      if (!b.querySelector('svg')) b.insertAdjacentHTML('afterbegin', STAR);
      b.addEventListener('click', () => toggle(b));
    }
    renderButtons();
  }

  function schedule() {
    clearInterval(timer);
    timer = document.visibilityState === 'visible' ? setInterval(load, REFRESH_MS) : null;
  }

  function init(helpers) {
    deps = helpers;
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', bind);
    else bind();
  }

  /** Load the list; once, after the access token is known. */
  function start() {
    if (started || !deps) return;
    started = true;
    load();
    schedule();
    document.addEventListener('visibilitychange', () => {
      if (document.visibilityState === 'visible') load();
      schedule();
    });
    // A deleted conversation leaves through a navigation; reload so it leaves the list too.
    window.addEventListener('hashchange', () => { if (!location.hash.startsWith('#/c/')) load(); });
  }

  /** The open conversation changed, or was renamed (`null` when none is open). */
  function setCurrent(conversation) {
    const before = current?.id;
    current = conversation || null;
    // Apps call this on every repaint of their header; the list is redrawn only when it changes.
    const listed = current && starred.find((c) => c.id === current.id);
    const renamed = listed && current.title && listed.title !== current.title;
    if (renamed) listed.title = current.title;
    if (renamed || before !== current?.id) renderSide();
    renderButtons();
  }

  return { init, start, setCurrent, refresh: load, isStarred };
})();
