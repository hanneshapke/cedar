'use strict';

// The badge beside the message box that says whether the model's answers came from the attested
// confidential VM. The server reads it from the attesting proxy (`pap serve`) the model is reached
// through, when CHAT_CONFIDENTIAL_PROXY names its control listener (see src/api/confidential.rs):
// the proxy verified the VM before relaying anything, and audits each answer's receipt afterwards.
// Without a proxy the server says `configured: false` and no badge is shown.
//
// States: verified (every audited answer's receipt verified), waiting (no answer audited yet),
// failed (an answer's receipt did not verify), unreachable (the proxy didn't answer).
//
// The page hands over its helpers through cedarConfidential.init({ authHeaders, form }).

window.cedarConfidential = (() => {
  const POLL_MS = 10_000;
  const TEXT = {
    verified: 'Confidential model · verified',
    waiting: 'Confidential model · waiting for an answer',
    failed: 'Confidential model · a receipt FAILED',
    unreachable: 'Confidential model · proxy unreachable',
  };
  let deps = {};
  let badge = null;
  let timer = null;

  function tip(s) {
    const lines = [];
    if (s.state === 'verified' || s.state === 'waiting') {
      lines.push('The model runs in an Intel TDX VM with the GPU in confidential-computing mode.',
        'pap verified the VM (hardware quote, reviewed compose, TLS key bound to the attested keyset) before relaying anything.');
    }
    if (s.reachable) {
      lines.push(`Answers audited: ${s.checked} (${s.verified} receipts verified, ${s.failed} failed${s.pending ? `, ${s.pending} pending` : ''}).`);
      if (s.last_verified_at) lines.push(`Last verified: ${new Date(s.last_verified_at * 1000).toLocaleTimeString()}.`);
      if (s.latest && s.latest[0]) lines.push(`Latest receipt: ${s.latest[0].receipt_id}`);
    } else {
      lines.push('The attesting proxy did not answer, so no model call can go through it either.');
    }
    if (s.state === 'failed') lines.push('An answer whose receipt fails may not have come from the attested VM.');
    return lines.join('\n');
  }

  function render(s) {
    if (!s || !s.configured) { if (badge) badge.hidden = true; return; }
    if (!badge) {
      badge = document.createElement('span');
      badge.className = 'cedar-confidential';
      badge.setAttribute('role', 'status');
      badge.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 3l8 3v6c0 4.5-3.4 8.3-8 9-4.6-.7-8-4.5-8-9V6l8-3z"/><path class="ok" d="M8.5 12l2.5 2.5 4.5-5"/></svg><span class="cedar-confidential-text"></span>';
      const row = deps.form && deps.form.querySelector('.composer-row');
      const anchor = row && row.querySelector('.private-offer, [data-private-toggle]');
      if (row) row.insertBefore(badge, anchor || row.querySelector('.send'));
      else return;
    }
    badge.hidden = false;
    badge.dataset.state = s.state;
    badge.querySelector('.cedar-confidential-text').textContent = TEXT[s.state] || TEXT.unreachable;
    badge.title = tip(s);
  }

  async function poll() {
    try {
      const res = await fetch('/api/confidential', { headers: deps.authHeaders ? deps.authHeaders() : {} });
      if (res.ok) render(await res.json());
    } catch (_) {
      render({ configured: !!badge, reachable: false, state: 'unreachable' });
    }
  }

  function init(d) {
    deps = d || {};
    poll();
    clearInterval(timer);
    timer = setInterval(poll, POLL_MS);
    // A finished answer is audited just after delivery: look again soon after one.
    document.addEventListener('visibilitychange', () => { if (!document.hidden) poll(); });
  }

  return { init, poll };
})();
