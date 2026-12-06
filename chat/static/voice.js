'use strict';

// Voice input, shared by every page with a message box: a microphone button that records what
// you say, has this Cedar write it down (POST /api/voice/transcribe) and puts the text into the
// box, where you read it before you send it. The writing down happens on the computer Cedar
// runs on (cedar's src/media/speech.rs): the recording goes to that computer and nowhere else.
//
// The button shows only where it can work: voice input is turned on (GET /api/voice says
// "ready") and the browser may use the microphone here, which takes HTTPS or localhost.
//
// The recording is made with MediaRecorder in whatever the browser records (WebM, MP4), then
// decoded and resampled here to what the server takes: a WAV file of 16-bit samples, 16,000 a
// second, on one channel. Nothing of it is kept in the page afterwards.
//
// The Voice page of Settings (framed by settings-shell.js, id `voice`) turns voice input on and
// off: on downloads the model the first time, with a progress bar. It registers only where the
// Settings dialog is.
//
// A page hands over its elements and helpers through cedarVoice.init():
//
//   api(method, path, body) -> Promise<json>   the page's /api client (sends the access token)
//   authHeaders() -> object                    the access token as a header, for the recording
//   toast(message)                             a short notice
//   textarea                                   the message box the text goes into
//   before                                     the element the microphone button goes before
//   className                                  the page's own class for the button, beside ours

const cedarVoice = (() => {
  const ADMIN_KEY = 'cedar-chat-admin';
  const RATE = 16000;
  /** How often the Settings page asks how far the download is. */
  const POLL_MS = 1000;
  const MIC = '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5.5 11a6.5 6.5 0 0 0 13 0M12 17.5V21M8.5 21h7"/></svg>';

  let deps = null;
  let status = null;      // GET /api/voice, as last loaded
  let button = null;
  let label = null;
  let phase = 'idle';     // 'idle' | 'recording' | 'writing'
  let recorder = null;
  let stream = null;
  let chunks = [];
  let discard = false;
  let startedAt = 0;
  let tick = null;
  let limit = null;
  let section = null;     // the Settings page, while it is open
  let poll = null;

  function el(tag, className, text) {
    const e = document.createElement(tag);
    if (className) e.className = className;
    if (text !== undefined) e.textContent = text;
    return e;
  }

  /** Whether this browser may record here at all. */
  function canRecord() {
    return Boolean(window.isSecureContext && navigator.mediaDevices?.getUserMedia && window.MediaRecorder
      && (window.AudioContext || window.webkitAudioContext) && (window.OfflineAudioContext || window.webkitOfflineAudioContext));
  }

  function megabytes(bytes) {
    return cedarI18n.number(Math.round(bytes / 1e6), { useGrouping: false });
  }

  // -- the recording -----------------------------------------------------------------------------

  /** The recording as 16-bit samples at 16,000 a second on one channel. */
  async function toSamples(blob) {
    const Ctx = window.AudioContext || window.webkitAudioContext;
    const Offline = window.OfflineAudioContext || window.webkitOfflineAudioContext;
    const ctx = new Ctx();
    let decoded;
    try {
      decoded = await ctx.decodeAudioData(await blob.arrayBuffer());
    } finally {
      ctx.close().catch(() => {});
    }
    const frames = Math.max(1, Math.ceil(decoded.duration * RATE));
    // One channel out: the context mixes the recording's channels down and resamples it.
    const offline = new Offline(1, frames, RATE);
    const source = offline.createBufferSource();
    source.buffer = decoded;
    source.connect(offline.destination);
    source.start();
    const rendered = (await offline.startRendering()).getChannelData(0);
    const samples = new Int16Array(rendered.length);
    for (let i = 0; i < rendered.length; i += 1) {
      const v = Math.max(-1, Math.min(1, rendered[i]));
      samples[i] = v < 0 ? v * 32768 : v * 32767;
    }
    return samples;
  }

  /** A WAV file of the samples: the plain 44-byte header, then the samples. */
  function toWav(samples) {
    const buffer = new ArrayBuffer(44 + samples.length * 2);
    const view = new DataView(buffer);
    const ascii = (at, text) => { for (let i = 0; i < text.length; i += 1) view.setUint8(at + i, text.charCodeAt(i)); };
    ascii(0, 'RIFF');
    view.setUint32(4, 36 + samples.length * 2, true);
    ascii(8, 'WAVEfmt ');
    view.setUint32(16, 16, true);
    view.setUint16(20, 1, true);          // PCM
    view.setUint16(22, 1, true);          // one channel
    view.setUint32(24, RATE, true);
    view.setUint32(28, RATE * 2, true);   // bytes a second
    view.setUint16(32, 2, true);          // bytes a frame
    view.setUint16(34, 16, true);         // bits a sample
    ascii(36, 'data');
    view.setUint32(40, samples.length * 2, true);
    for (let i = 0; i < samples.length; i += 1) view.setInt16(44 + i * 2, samples[i], true);
    return new Blob([buffer], { type: 'audio/wav' });
  }

  async function writeDown(wav) {
    const headers = { ...(deps.authHeaders ? deps.authHeaders() : {}), 'Content-Type': 'audio/wav' };
    const res = await fetch('/api/voice/transcribe', { method: 'POST', headers, body: wav });
    const data = await res.json().catch(() => null);
    if (!res.ok) throw new Error(data?.error?.message || tr('voice.requestFailed', { status: String(res.status) }));
    return String(data?.text || '');
  }

  /** Puts the text where the cursor is, with a space on either side where words would touch. */
  function insert(text) {
    const box = deps.textarea;
    const start = box.selectionStart ?? box.value.length;
    const end = box.selectionEnd ?? box.value.length;
    const before = box.value.slice(0, start);
    const after = box.value.slice(end);
    const lead = before && !/\s$/.test(before) ? ' ' : '';
    const trail = after && !/^\s/.test(after) ? ' ' : '';
    box.value = `${before}${lead}${text}${trail}${after}`;
    const at = before.length + lead.length + text.length;
    box.setSelectionRange(at, at);
    // The page's own listeners grow the box and enable Send.
    box.dispatchEvent(new Event('input', { bubbles: true }));
    box.focus();
  }

  function release() {
    clearInterval(tick);
    clearTimeout(limit);
    tick = null;
    limit = null;
    for (const track of stream?.getTracks() || []) track.stop();
    stream = null;
    recorder = null;
    chunks = [];
  }

  function elapsed() {
    const s = Math.floor((Date.now() - startedAt) / 1000);
    return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
  }

  function sync() {
    // A recording can be attached where the agent can write it down: voice input is on, and the
    // server lets the agent use it (attach.js; cedar refuses one otherwise).
    if (typeof cedarAttach !== 'undefined') cedarAttach.setAudio(Boolean(status?.enabled) && status?.tool !== false);
    if (!button) return;
    button.hidden = !(status?.state === 'ready' && canRecord());
    button.classList.toggle('recording', phase === 'recording');
    button.classList.toggle('writing', phase === 'writing');
    button.disabled = phase === 'writing';
    button.setAttribute('aria-pressed', String(phase === 'recording'));
    const what = phase === 'recording' ? tr('voice.stop') : phase === 'writing' ? tr('voice.writing') : tr('voice.start');
    button.title = what;
    button.setAttribute('aria-label', what);
    label.textContent = phase === 'recording' ? elapsed() : phase === 'writing' ? '…' : '';
    label.hidden = phase === 'idle';
  }

  async function finish(type) {
    const blob = new Blob(chunks, { type });
    const dropped = discard;
    release();
    if (dropped || !blob.size) { phase = 'idle'; sync(); return; }
    phase = 'writing';
    sync();
    try {
      const text = await writeDown(toWav(await toSamples(blob)));
      if (text) insert(text);
      else deps.toast(tr('voice.nothingHeard'));
    } catch (e) {
      deps.toast(tr('voice.failed', { error: e.message }));
    } finally {
      phase = 'idle';
      sync();
    }
  }

  async function start() {
    discard = false;
    try {
      stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true } });
    } catch (e) {
      const refused = e?.name === 'NotAllowedError' || e?.name === 'SecurityError';
      deps.toast(refused ? tr(window.__CEDAR_DESKTOP_APP__ ? 'voice.micRefusedApp' : 'voice.micRefused') : tr('voice.noMic'));
      return;
    }
    try {
      recorder = new MediaRecorder(stream);
    } catch {
      release();
      deps.toast(tr('voice.noMic'));
      return;
    }
    chunks = [];
    const mine = recorder;
    mine.addEventListener('dataavailable', (e) => { if (e.data?.size) chunks.push(e.data); });
    mine.addEventListener('stop', () => finish(mine.mimeType));
    mine.addEventListener('error', () => { discard = true; if (mine.state !== 'inactive') mine.stop(); deps.toast(tr('voice.noMic')); });
    mine.start();
    startedAt = Date.now();
    phase = 'recording';
    tick = setInterval(sync, 500);
    // The server writes down at most this much; stop there rather than record what is refused.
    limit = setTimeout(stop, ((status?.max_seconds || 120) - 1) * 1000);
    sync();
  }

  function stop() {
    if (recorder && recorder.state !== 'inactive') recorder.stop();
  }

  /** Stops without writing anything down. */
  function cancel() {
    if (phase !== 'recording') return;
    discard = true;
    stop();
  }

  function bindButton() {
    if (!deps.textarea || !deps.before) return;
    button = el('button', `cedar-voice-btn ${deps.className || ''}`.trim());
    button.type = 'button';
    button.hidden = true;
    button.innerHTML = MIC;
    label = el('span', 'cedar-voice-time');
    label.hidden = true;
    button.append(label);
    button.addEventListener('click', () => {
      if (phase === 'idle') start();
      else if (phase === 'recording') stop();
    });
    document.addEventListener('keydown', (e) => { if (e.key === 'Escape' && phase === 'recording') { e.preventDefault(); cancel(); } });
    // A page left mid-sentence lets go of the microphone.
    window.addEventListener('pagehide', cancel);
    deps.before.before(button);
    sync();
  }

  /** Ask the server again whether voice input is on, and show or hide the button by it. */
  async function refresh() {
    try {
      status = await deps.api('GET', '/voice');
    } catch {
      status = null;   // an older server, or one that can't be reached: no button
    }
    sync();
    return status;
  }

  // -- the Settings page -------------------------------------------------------------------------

  function shell() {
    return typeof cedarSettingsShell === 'undefined' ? null : cedarSettingsShell;
  }

  function adminToken() {
    try { return sessionStorage.getItem(ADMIN_KEY) || ''; } catch { return ''; }
  }

  /** A call that changes the server's setup: with the admin token, where the page has one. */
  async function manage(method, body) {
    const headers = { ...(deps.authHeaders ? deps.authHeaders() : {}) };
    if (adminToken()) headers['X-Admin-Token'] = adminToken();
    if (body !== undefined) headers['Content-Type'] = 'application/json';
    const res = await fetch('/api/voice', { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
    const data = await res.json().catch(() => null);
    if (!res.ok) throw new Error(data?.error?.message || tr('voice.requestFailed', { status: String(res.status) }));
    return data;
  }

  function act(labelText, run, className = 'copy-btn') {
    const b = el('button', className, labelText);
    b.type = 'button';
    b.addEventListener('click', async () => {
      b.disabled = true;
      try {
        const next = await run();
        if (next) status = next;
      } catch (e) {
        deps.toast(e.message);
      }
      sync();
      draw();
    });
    return b;
  }

  const turnOn = () => manage('PUT', { enabled: true });
  const turnOff = () => manage('PUT', { enabled: false });
  async function removeDownload() {
    if (!(await cedarConfirm(tr('voice.removeConfirm'), { ok: tr('voice.remove') }))) return null;
    return manage('DELETE');
  }

  function stateBadge(s) {
    const [text, kind] = {
      ready: [tr('voice.state.on'), 'ok'],
      installing: [tr('voice.state.installing'), 'warn'],
      failed: [tr('voice.state.failed'), 'warn'],
      unsupported: [tr('voice.state.unsupported'), ''],
    }[s.state] || [tr('voice.state.off'), ''];
    return el('span', `cedar-set-badge ${kind}`.trim(), text);
  }

  function progress(s) {
    const wrap = el('div', 'cedar-voice-progress');
    const bar = el('progress');
    bar.max = s.total || 1;
    // Checking and unpacking have no number of their own: the bar waits where the download ended.
    bar.value = Math.min(s.got, s.total || 1);
    const text = s.step === 'checking' ? tr('voice.step.checking')
      : s.step === 'unpacking' ? tr('voice.step.unpacking')
      : tr('voice.step.downloading', { got: megabytes(s.got), total: megabytes(s.total) });
    wrap.append(bar, el('small', '', text));
    return wrap;
  }

  function draw() {
    if (!section) return;
    clearTimeout(poll);
    poll = null;
    const s = status;
    if (!s) {
      section.replaceChildren(el('p', 'cedar-set-error', tr('voice.loadFailed')));
      return;
    }
    const row = el('div', 'cedar-set-integration');
    const main = el('div', 'cedar-set-integration-main');
    const side = el('div', 'cedar-set-integration-side');
    main.append(el('strong', '', tr('voice.title')));
    main.append(el('small', '', s.custom ? tr('voice.custom') : tr('voice.what', { model: s.model.label, author: s.model.author })));
    side.append(stateBadge(s));
    row.append(main, side);
    const parts = [row];

    if (s.state === 'unsupported') {
      parts.push(el('p', 'cedar-set-note', tr('voice.unsupported')));
    } else if (s.state === 'installing') {
      main.append(progress(s));
      side.append(act(tr('voice.stopDownload'), turnOff));
      poll = setTimeout(async () => { await refresh(); draw(); }, POLL_MS);
    } else if (s.state === 'failed') {
      parts.push(el('p', 'cedar-set-error', tr('voice.installFailed', { error: s.error || '' })));
      side.append(act(tr('voice.retry'), turnOn, 'copy-btn primary'), act(tr('voice.turnOff'), turnOff));
    } else if (s.state === 'ready') {
      side.append(act(tr('voice.turnOff'), turnOff));
    } else {
      const first = !s.installed && !s.custom;
      side.append(act(first ? tr('voice.turnOnDownload', { size: megabytes(s.download_bytes) }) : tr('voice.turnOn'), turnOn, 'copy-btn primary'));
    }
    if (s.installed && !s.custom && s.state !== 'installing') side.append(act(tr('voice.remove'), removeDownload));

    if (s.state === 'ready') {
      parts.push(el('p', 'cedar-set-note', canRecord() ? tr('voice.howTo', { seconds: String(s.max_seconds) }) : tr('voice.needsHttps')));
    }
    if (!s.custom && s.state !== 'unsupported') {
      const notes = el('ul', 'cedar-voice-notes');
      for (const key of ['voice.note.local', 'voice.note.languages', 'voice.note.speed']) {
        notes.append(el('li', '', tr(key, { count: String(s.model.languages.length), size: megabytes(s.download_bytes) })));
      }
      if (s.tool !== false) notes.append(el('li', '', tr('voice.note.agent')));
      notes.append(el('li', '', tr('voice.note.license', { model: s.model.label, author: s.model.author, license: s.model.license, runtime: s.runtime })));
      parts.push(notes);
    }
    section.replaceChildren(...parts);
    shell()?.refresh('voice');
  }

  async function renderPage(sectionEl) {
    section = sectionEl;
    section.replaceChildren(el('p', 'cedar-set-note', tr('voice.checking')));
    await refresh();
    draw();
  }

  function summary() {
    if (!status) return null;
    if (status.state === 'ready') return tr('voice.state.on');
    if (status.state === 'installing') return { text: tr('voice.state.installing'), kind: '' };
    if (status.state === 'failed') return { text: tr('voice.state.failed'), kind: 'warn' };
    return { text: tr('voice.state.off'), kind: '' };
  }

  function bind() {
    bindButton();
    // Where the Settings dialog is, its body gets the page's section; the Today page has none.
    const body = document.getElementById('settings-body');
    if (shell() && body) {
      if (!body.querySelector('.settings-page[data-page="voice"]')) {
        const page = el('section', 'settings-page');
        page.dataset.page = 'voice';
        page.id = 'voice-section';
        page.hidden = true;
        page.setAttribute('aria-live', 'polite');
        body.append(page);
      }
      shell().register({
        id: 'voice', label: tr('voice.label'), title: tr('voice.title'),
        description: tr('voice.description'),
        render: renderPage, summary, footer: false,
      });
    }
    refresh().then(() => shell()?.refresh('voice'));
  }

  function init(helpers) {
    deps = helpers;
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', bind);
    else bind();
  }

  return { init, refresh, toWav };
})();
