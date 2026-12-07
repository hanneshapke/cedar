'use strict';

// The badge beside the message box that says whether the model runs in the attested confidential
// VM, and the hold on Send while it can't be said. The server reads it from the attesting proxy
// (`pap serve`) the model is reached through (see src/api/confidential.rs):
//
//   - pap's own check of the VM, made before anything is sent (CHAT_CONFIDENTIAL_STATUS);
//   - pap's audit of each answer's receipt, made after it is delivered (CHAT_CONFIDENTIAL_PROXY).
//
// States: verified (green), waiting (no VM check to read and no answer audited yet: yellow, Send
// stays on), failed or unreachable (red, Send is held). The server holds the message back too, so
// this is only what the page shows. Without a proxy the server says `configured: false` and
// nothing is shown or held.
//
// A failed receipt keeps it red until whoever manages the models acknowledges it (the badge's
// Acknowledge button, POST /api/confidential/acknowledge); one that fails after that counts again.
//
// The page hands over its helpers through cedarConfidential.init({ authHeaders, form, row?,
// before?, send? }): the badge goes into `row` before `before`, and `send` is dimmed while held.
// The chat page's composer is the default; the Today page names its own.
//
// Its text is in i18n/confidential.js. The server's reasons are English; reason() translates the
// ones it knows. pap's own check names stay as pap reports them.

window.cedarConfidential = (() => {
  const POLL_MS = 10_000;
  let deps = {};
  let badge = null;
  let timer = null;
  let blocked = false;

  // cedarI18n is a top-level const of i18n.js, so it isn't on window.
  const tr = (key, params) => (typeof cedarI18n !== 'undefined' ? cedarI18n.t(key, params) : key);
  const loc = typeof cedarI18n !== 'undefined' ? cedarI18n.locale : undefined;

  // The server's reason for holding (src/confidential.rs), in the user's language.
  const RECEIPT_FAILED = "an answer's receipt did not verify";
  function reason(r) {
    const known = {
      [RECEIPT_FAILED]: tr('confidential.reason.receiptFailed'),
      "pap's verification of the VM failed": tr('confidential.reason.vmFailed'),
      "pap hasn't verified the VM": tr('confidential.reason.vmPending'),
      "the VM's attested keyset has expired": tr('confidential.reason.vmExpired'),
      "pap's check of the VM can't be read": tr('confidential.reason.vmUnreadable'),
      "pap can't be reached": tr('confidential.reason.papUnreachable'),
    };
    return known[r] || r;
  }

  function label(s) {
    const n = s.receipts && s.receipts.reachable ? s.receipts.verified : 0;
    switch (s.state) {
      case 'verified': return s.vm && s.vm.verified
        ? (n ? tr('confidential.label.verifiedAnswers', { count: n }) : tr('confidential.label.verified'))
        : tr('confidential.label.answersVerified', { count: n });
      case 'waiting': return tr('confidential.label.waiting');
      case 'failed': return tr('confidential.label.failed');
      default: return tr('confidential.label.unreachable');
    }
  }

  function tip(s) {
    const lines = [];
    if (s.reason) lines.push(tr('confidential.tip.held', { reason: reason(s.reason) }), '');
    const vm = s.vm;
    if (vm && vm.available) {
      lines.push(tr('confidential.tip.vm', {
        when: vm.seen_at ? ` (${new Date(vm.seen_at).toLocaleString(loc)})` : '',
        verdict: vm.verified ? tr('confidential.tip.vm.verified') : tr('confidential.tip.vm.notVerified'),
      }));
      for (const c of vm.checks || []) lines.push(`  ${c.status === 'pass' ? '✓' : c.status === 'skip' ? '–' : '✗'} ${c.id} ${c.title}`);
      if (vm.compose) lines.push(`  ${tr('confidential.tip.compose', { compose: vm.compose.slice(0, 16), tee: vm.tee_type || '?' })}`);
      if (vm.tls_spki) lines.push(`  ${tr('confidential.tip.tlsKey', { spki: vm.tls_spki.slice(0, 16) })}`);
      if (vm.keyset_not_after) {
        const until = tr('confidential.tip.keysetUntil', { time: new Date(vm.keyset_not_after * 1000).toLocaleString(loc) });
        lines.push(`  ${until}${vm.expired ? ` ${tr('confidential.tip.expired')}` : ''}`);
      }
    } else if (vm) {
      lines.push(tr('confidential.tip.vmUnreadable'));
    } else {
      lines.push(tr('confidential.tip.vmNoSource'));
    }
    lines.push('');
    const r = s.receipts || {};
    if (r.reachable) {
      lines.push(tr('confidential.tip.receipts', { count: r.checked, verified: r.verified, failed: r.failed }));
      if (r.pending) lines.push(`  ${tr('confidential.tip.pending', { count: r.pending })}`);
      if (r.acknowledged) lines.push(`  ${tr('confidential.tip.acknowledged', { count: r.acknowledged })}`);
      if (r.last_verified_at) lines.push(`  ${tr('confidential.tip.lastVerified', { time: new Date(r.last_verified_at * 1000).toLocaleTimeString(loc) })}`);
      if (r.latest && r.latest[0]) lines.push(`  ${tr('confidential.tip.latest', { id: r.latest[0].receipt_id })}`);
    } else {
      lines.push(tr('confidential.tip.papUnreachable'));
    }
    return lines.join('\n');
  }

  function hold(on) {
    blocked = on;
    const send = deps.send || (deps.form && deps.form.querySelector('.send'));
    if (send) send.classList.toggle('cedar-confidential-held', on);
  }

  // Only a failed receipt can be acknowledged: an unverified VM or an unreachable pap can't.
  const acknowledgeable = (s) => s.state === 'failed' && s.receipts && s.receipts.failed > 0
    && s.reason === RECEIPT_FAILED;

  async function acknowledge(e) {
    e.preventDefault();
    e.stopPropagation();
    const ok = window.confirm(tr('confidential.acknowledge.confirm'));
    if (!ok) return;
    // The admin token Settings keeps for this browser session, for a server where only admins
    // manage the models (CHAT_MODELS_ACCESS=admins).
    let admin = '';
    try { admin = sessionStorage.getItem('cedar-chat-admin') || ''; } catch (_) { /* none */ }
    const headers = { ...(deps.authHeaders ? deps.authHeaders() : {}), ...(admin ? { 'X-Admin-Token': admin } : {}) };
    const res = await fetch('/api/confidential/acknowledge', { method: 'POST', headers });
    if (res.ok) render(await res.json());
    else window.alert(res.status === 403 ? tr('confidential.acknowledge.forbidden') : tr('confidential.acknowledge.failed', { status: res.status }));
  }

  function render(s) {
    if (!s || !s.configured) { if (badge) badge.hidden = true; hold(false); return; }
    if (!badge) {
      badge = document.createElement('span');
      badge.className = 'cedar-confidential';
      badge.setAttribute('role', 'status');
      badge.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 3l8 3v6c0 4.5-3.4 8.3-8 9-4.6-.7-8-4.5-8-9V6l8-3z"/><path class="ok" d="M8.5 12l2.5 2.5 4.5-5"/></svg><span class="cedar-confidential-text"></span><button type="button" class="cedar-confidential-ack" hidden></button>';
      const ack = badge.querySelector('.cedar-confidential-ack');
      ack.textContent = tr('confidential.acknowledge');
      ack.addEventListener('click', acknowledge);
      const row = deps.row || (deps.form && deps.form.querySelector('.composer-row'));
      if (!row) return;
      const before = deps.before || row.querySelector('.private-offer, [data-private-toggle]') || row.querySelector('.send');
      row.insertBefore(badge, before && before.parentNode === row ? before : null);
    }
    badge.hidden = false;
    badge.dataset.state = s.state;
    badge.querySelector('.cedar-confidential-text').textContent = label(s);
    badge.title = tip(s);
    badge.querySelector('.cedar-confidential-ack').hidden = !acknowledgeable(s);
    hold(s.ok === false);
  }

  async function poll() {
    try {
      const res = await fetch('/api/confidential', { headers: deps.authHeaders ? deps.authHeaders() : {} });
      if (res.ok) render(await res.json());
      else if (badge) render({ configured: true, ok: false, state: 'unreachable', reason: tr('confidential.reason.serverCheck') });
    } catch (_) {
      if (badge) render({ configured: true, ok: false, state: 'unreachable', reason: tr('confidential.reason.serverUnreachable') });
    }
  }

  // Held: Send and Enter do nothing but look again, ahead of the page's own handlers (capture).
  function guard(e) {
    if (!blocked) return;
    if (e.type === 'keydown' && !(e.key === 'Enter' && !e.shiftKey && !e.isComposing)) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    poll();
  }

  function init(d) {
    deps = d || {};
    if (deps.form) {
      deps.form.addEventListener('submit', guard, true);
      deps.form.addEventListener('keydown', guard, true);
    }
    poll();
    clearInterval(timer);
    timer = setInterval(poll, POLL_MS);
    document.addEventListener('visibilitychange', () => { if (!document.hidden) poll(); });
  }

  return { init, poll };
})();
