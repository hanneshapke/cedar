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

window.cedarConfidential = (() => {
  const POLL_MS = 10_000;
  let deps = {};
  let badge = null;
  let timer = null;
  let blocked = false;

  const answers = (n) => `${n} answer${n === 1 ? '' : 's'}`;

  function label(s) {
    const n = s.receipts && s.receipts.reachable ? s.receipts.verified : 0;
    switch (s.state) {
      case 'verified': return s.vm && s.vm.verified
        ? `Confidential · VM verified${n ? ` · ${answers(n)}` : ''}`
        : `Confidential · ${answers(n)} verified`;
      case 'waiting': return 'Confidential · not checked yet';
      case 'failed': return 'Confidential · NOT VERIFIED, sending held';
      default: return 'Confidential · can\'t verify, sending held';
    }
  }

  function tip(s) {
    const lines = [];
    if (s.reason) lines.push(`Held: ${s.reason}.`, '');
    const vm = s.vm;
    if (vm && vm.available) {
      lines.push(`Before sending: pap verified the VM${vm.seen_at ? ` (${new Date(vm.seen_at).toLocaleString()})` : ''}: ${vm.verified ? 'VERIFIED' : 'NOT VERIFIED'}`);
      for (const c of vm.checks || []) lines.push(`  ${c.status === 'pass' ? '✓' : c.status === 'skip' ? '–' : '✗'} ${c.id} ${c.title}`);
      if (vm.compose) lines.push(`  compose ${vm.compose.slice(0, 16)}…  TEE ${vm.tee_type || '?'}`);
      if (vm.tls_spki) lines.push(`  TLS key ${vm.tls_spki.slice(0, 16)}… (pinned; made inside the VM)`);
      if (vm.keyset_not_after) lines.push(`  keyset valid until ${new Date(vm.keyset_not_after * 1000).toLocaleString()}${vm.expired ? ' (EXPIRED)' : ''}`);
    } else if (vm) {
      lines.push("Before sending: pap's check of the VM can't be read.");
    } else {
      lines.push("Before sending: pap checks the VM before relaying anything, but no status source is set to show it here.");
    }
    lines.push('');
    const r = s.receipts || {};
    if (r.reachable) {
      lines.push(`After each answer: pap audited ${r.checked} receipts: ${r.verified} verified, ${r.failed} failed${r.pending ? `, ${r.pending} pending` : ''}.`);
      if (r.acknowledged) lines.push(`  ${r.acknowledged} failed receipt${r.acknowledged === 1 ? '' : 's'} acknowledged`);
      if (r.last_verified_at) lines.push(`  last verified ${new Date(r.last_verified_at * 1000).toLocaleTimeString()}`);
      if (r.latest && r.latest[0]) lines.push(`  latest ${r.latest[0].receipt_id}`);
    } else {
      lines.push("After each answer: pap can't be reached, so no model call goes through either.");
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
    && s.reason === "an answer's receipt did not verify";

  async function acknowledge(e) {
    e.preventDefault();
    e.stopPropagation();
    const ok = window.confirm('Acknowledge the failed receipts and send to the model again?\n\n'
      + 'Do this only once you know why they failed. A receipt that fails after this holds sending again.');
    if (!ok) return;
    // The admin token Settings keeps for this browser session, for a server where only admins
    // manage the models (CHAT_MODELS_ACCESS=admins).
    let admin = '';
    try { admin = sessionStorage.getItem('cedar-chat-admin') || ''; } catch (_) { /* none */ }
    const headers = { ...(deps.authHeaders ? deps.authHeaders() : {}), ...(admin ? { 'X-Admin-Token': admin } : {}) };
    const res = await fetch('/api/confidential/acknowledge', { method: 'POST', headers });
    if (res.ok) render(await res.json());
    else window.alert(res.status === 403 ? 'Only whoever manages the models can acknowledge this.' : `Could not acknowledge (${res.status}).`);
  }

  function render(s) {
    if (!s || !s.configured) { if (badge) badge.hidden = true; hold(false); return; }
    if (!badge) {
      badge = document.createElement('span');
      badge.className = 'cedar-confidential';
      badge.setAttribute('role', 'status');
      badge.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 3l8 3v6c0 4.5-3.4 8.3-8 9-4.6-.7-8-4.5-8-9V6l8-3z"/><path class="ok" d="M8.5 12l2.5 2.5 4.5-5"/></svg><span class="cedar-confidential-text"></span><button type="button" class="cedar-confidential-ack" hidden>Acknowledge</button>';
      badge.querySelector('.cedar-confidential-ack').addEventListener('click', acknowledge);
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
      else if (badge) render({ configured: true, ok: false, state: 'unreachable', reason: 'the chat server could not check' });
    } catch (_) {
      if (badge) render({ configured: true, ok: false, state: 'unreachable', reason: 'the chat server could not be reached' });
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
