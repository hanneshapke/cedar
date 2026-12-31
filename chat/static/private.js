'use strict';

// Private chats, shared by every UI. A private conversation is for something you want neither
// remembered nor kept: it is in no conversation list, search or inbox, Cedar reads and writes no
// memory or records in it and keeps no trace of it, nothing about it is sent as a notification,
// and it is deleted when you leave it (the server deletes one that was never left, such as a
// closed tab, once it has been idle for a day).
//
// Three pieces:
//
//   - Where a private chat is started: the page's own offers (`[data-private-toggle]`, the card
//     under the message box on the home screen; "New private chat" in the drawer calls want()),
//     which decide whether the chat about to start is private. The "Private" button in the
//     composer does that on a page without such an offer; in a private chat it is shown pressed,
//     and can't be changed (a conversation is private from its first message or not at all).
//   - A note above the message box that says what private means, with "End chat" once the chat
//     has started.
//   - Leaving: when the open conversation changes away from a private one, that one is deleted
//     (DELETE /api/conversations/{id}), a response still being written included.
//
// While a private chat is open (or about to start) <body> has the class `cedar-private`, and
// `cedar-private-open` once it has started: private.css hides what a private chat doesn't have
// (the star, the trace, contributing, making an agent of it).
//
// Each app hands over its helpers through cedarPrivate.init(), asks cedarPrivate.wanted() when it
// creates a conversation, and calls cedarPrivate.setCurrent(conversation) whenever the open
// conversation changes (where it calls cedarStar.setCurrent):
//
//   api(method, path, body) -> Promise<json>   the app's /api client (sends the access token)
//   toast(message)                             a short notice
//   form                                       the composer <form>
//   anchor                                     the model picker; the button goes after it and the
//                                              Tools and paperclip buttons that follow it
//   before                                     the element the note goes above (the message box)

const cedarPrivate = (() => {
  const ICON = '<svg viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" stroke="none" d="M16.56 13.58 14.49 11.51Q14.66 10.43 13.88 9.61Q13.1 8.8 11.94 8.96L9.92 6.94Q10.29 6.75 10.87 6.62Q11.45 6.49 12 6.49Q14.11 6.49 15.56 7.94Q17.01 9.39 17.01 11.5Q17.01 12.03 16.9 12.57Q16.79 13.1 16.56 13.58ZM19.98 17.01 18.03 15.05Q18.94 14.33 19.68 13.47Q20.42 12.61 20.96 11.5Q19.67 8.94 17.3 7.43Q14.94 5.91 12 5.91Q11.28 5.91 10.58 6.01Q9.88 6.1 9.26 6.28L7.11 4.13Q8.2 3.67 9.44 3.42Q10.68 3.17 12 3.17Q16.11 3.17 19.31 5.47Q22.52 7.77 23.95 11.5Q23.36 13.14 22.33 14.55Q21.29 15.96 19.98 17.01ZM19.9 23.61 15.55 19.3Q14.68 19.58 13.81 19.71Q12.94 19.83 12 19.83Q7.89 19.83 4.66 17.52Q1.43 15.22 .05 11.5Q.54 10.16 1.3 8.99Q2.05 7.83 3.06 6.84L.29 4.01L2.14 2.16L21.74 21.77ZM5.03 8.76Q4.38 9.43 3.91 10.06Q3.43 10.69 3.05 11.5Q4.32 14.07 6.69 15.58Q9.06 17.09 12 17.09Q12.28 17.09 12.59 17.08Q12.9 17.06 13.23 17.01L12.75 16.45Q12.57 16.49 12.38 16.5Q12.2 16.51 12 16.51Q9.89 16.51 8.44 15.06Q6.99 13.61 6.99 11.5Q6.99 11.3 7 11.13Q7 10.96 7.04 10.75ZM9.27 6.28 18.03 15.05Q18.95 14.33 19.7 13.46Q20.45 12.59 20.98 11.48Q19.71 8.92 17.34 7.41Q14.97 5.91 12.04 5.91Q11.32 5.91 10.61 6Q9.9 6.09 9.27 6.28ZM11.91 17.12Q12.23 17.12 12.56 17.1Q12.9 17.08 13.24 17.02L5.01 8.75Q4.35 9.41 3.85 10.06Q3.36 10.72 2.97 11.54Q4.24 14.1 6.61 15.61Q8.98 17.12 11.91 17.12Z"/></svg>';

  let deps = null;
  let wanted = false;   // the chat about to start is private
  let current = null;   // the open conversation, as the app last handed it over
  let button = null;
  let note = null;
  let text = null;
  let end = null;

  function el(tag, className, text) {
    const e = document.createElement(tag);
    if (className) e.className = className;
    if (text !== undefined) e.textContent = text;
    return e;
  }

  function render() {
    const open = Boolean(current?.private);
    const on = open || (!current && wanted);
    document.body.classList.toggle('cedar-private', on);
    document.body.classList.toggle('cedar-private-open', open);
    // The page's own offers of a private chat (the home screen's card): on or off with it.
    for (const offer of document.querySelectorAll('[data-private-toggle]')) offer.setAttribute('aria-pressed', String(on));
    if (!button) return;
    // The composer's button marks a private chat that is open. Before a chat starts it is only
    // there on a page that offers a private chat nowhere else.
    button.hidden = !open && (Boolean(current) || Boolean(document.querySelector('[data-private-toggle]')));
    button.disabled = open;
    button.setAttribute('aria-pressed', String(on));
    button.title = open ? tr('private.openTitle') : on ? tr('private.onTitle') : tr('private.offTitle');
    note.hidden = !on;
    // The whole of it before the chat starts; a reminder once it has.
    text.textContent = open ? tr('private.openNote') : tr('private.note');
    end.hidden = !open;
  }

  /** Delete a private conversation that was left. One the page already deleted is fine. Apps call
   *  this for one that was left before setCurrent() knew of it. */
  async function leave(conversation) {
    try {
      await deps.api('DELETE', `/conversations/${conversation.id}`);
      deps.toast(tr('private.ended'));
    } catch { /* already gone, or the server can't be reached: it deletes idle ones itself */ }
  }

  function bind() {
    const { form, anchor, before } = deps;
    button = el('button', 'copy-btn cedar-private-btn');
    button.type = 'button';
    button.innerHTML = ICON;
    button.append(el('span', 'lbl', tr('private.button')));
    button.addEventListener('click', () => { wanted = !wanted; render(); });
    // After the Tools button and the paperclip (with its file input), which follow the anchor.
    const clip = form.querySelector('.cedar-attach-btn');
    const picker = clip?.nextElementSibling;
    const last = picker?.matches('input[type="file"]') ? picker : clip || form.querySelector('.cedar-set-chip') || anchor;
    last.after(button);

    note = el('div', 'cedar-private-note');
    note.setAttribute('role', 'status');
    note.insertAdjacentHTML('afterbegin', ICON);
    text = el('span', 'cedar-private-text');
    note.append(text);
    end = el('button', 'copy-btn cedar-private-end', tr('private.end'));
    end.type = 'button';
    end.title = tr('private.endTitle');
    // Leaving through the app's own route: the hash change opens the new-chat screen, which
    // hands over `null`, and that is what deletes the conversation.
    end.addEventListener('click', () => { location.hash = '#/'; });
    note.append(end);
    before.before(note);
    for (const offer of document.querySelectorAll('[data-private-toggle]')) {
      offer.addEventListener('click', () => { if (!current) { wanted = !wanted; render(); } });
    }
    render();
  }

  /** Make the chat about to start private (or ordinary again). */
  function want(on) {
    wanted = Boolean(on);
    render();
  }

  function init(helpers) {
    deps = helpers;
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', bind);
    else bind();
  }

  /** The open conversation changed (`null` when none is open). Apps call this on every repaint
   *  of their header, so it only acts when the conversation is another one. */
  function setCurrent(conversation) {
    const before = current;
    current = conversation || null;
    if (before?.id !== current?.id) {
      if (before?.private) leave(before);
      // The next new chat is an ordinary one again, unless this is the private chat just started.
      if (current) wanted = false;
    }
    render();
  }

  return { init, setCurrent, leave, want, wanted: () => wanted && !current };
})();
