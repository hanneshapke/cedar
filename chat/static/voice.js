'use strict';

// Voice input, shared by every page with a message box: a microphone button that records what
// you say, has this Cedar write it down (POST /api/voice/transcribe) and puts the text into the
// box, where you read it before you send it. The writing down happens where an admin chose
// (cedar's src/media/speech): on the computer Cedar runs on, where the recording goes nowhere
// else, or by a provider of speech models, which gets the recording's sound.
//
// The button shows only where it can work: voice input is turned on (GET /api/voice says
// "ready") and the browser may use the microphone here, which takes HTTPS or localhost. In a
// private chat (private.js) it is hidden while recordings would go to a provider.
//
// The recording is made with MediaRecorder in whatever the browser records (WebM, MP4), then
// decoded and resampled here to what the server takes: a WAV file of 16-bit samples, 16,000 a
// second, on one channel. Nothing of it is kept in the page afterwards.
//
// The Voice page of Settings (framed by settings-shell.js, id `voice`) chooses where recordings
// are written down, as the Pictures page (pictures.js) does for pictures: nowhere (the default),
// on this computer (the first time downloads the model, with a progress bar), or by a provider
// the person names, with its key; the providers offered are the `speech_providers` of
// /model-servers.json. A speech server of the person's own that speaks OpenAI's audio API has a
// card of its own, as a model server has in Settings → Models: the `speech_presets` fill in the
// usual ones, and Cohere Transcribe comes with the steps to start it. It registers only
// where the Settings dialog is.
//
// A page hands over its elements and helpers through cedarVoice.init():
//
//   api(method, path, body) -> Promise<json>   the page's /api client (sends the access token)
//   authHeaders() -> object                    the access token as a header, for the recording
//   toast(message)                             a short notice
//   textarea                                   the message box the text goes into
//   before                                     the element the microphone button goes before
//   className                                  the page's own class for the button, beside ours
//
// The page has a second half, where the agent has text read aloud (tts.js, on the chat page
// alone): a switch at the top of it says which half shows, and openPage() opens either.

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
  let section = null;     // this half of the Settings page, while it is open
  let half = 'in';        // which half shows: 'in' (speech to text) | 'out' (text to speech)
  let poll = null;
  let providers = [];     // /model-servers.json's speech_providers
  let presets = [];       // and its speech_presets: speech servers people run themselves
  /** What is typed in the two server forms, kept over a redraw. */
  const forms = { hosted: null, own: null };
  const OTHER = '';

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

  /** A private chat is open or about to start (private.js marks <body>), and recordings would
   *  leave the computer: then nothing of it is recorded. */
  function heldBack() {
    return Boolean(status?.leaves_computer) && document.body.classList.contains('cedar-private');
  }

  function sync() {
    // A recording can be attached where the agent can write it down: voice input is on, and the
    // server lets the agent use it (attach.js; cedar refuses one otherwise).
    if (typeof cedarAttach !== 'undefined') cedarAttach.setAudio(Boolean(status?.enabled) && status?.tool !== false && !heldBack());
    if (!button) return;
    button.hidden = !(status?.state === 'ready' && canRecord() && !heldBack());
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
    // What Cedar is saying would be recorded with the person.
    if (typeof cedarReadAloud !== 'undefined') cedarReadAloud.stop();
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
        if (next) { status = next; forms.hosted = null; forms.own = null; }
      } catch (e) {
        deps.toast(e.message);
      }
      sync();
      draw();
    });
    return b;
  }

  const choose = (mode, more) => manage('PUT', { mode, ...more });
  async function removeDownload() {
    if (!(await cedarConfirm(tr('voice.removeConfirm'), { ok: tr('voice.remove') }))) return null;
    return manage('DELETE');
  }

  function badge(text, kind) {
    return el('span', `cedar-set-badge ${kind || ''}`.trim(), text);
  }

  function notes(lines) {
    const list = el('ul', 'cedar-voice-notes');
    for (const line of lines) list.append(el('li', '', line));
    return list;
  }

  // -- on this computer --------------------------------------------------------------------------

  function progress(local) {
    const wrap = el('div', 'cedar-voice-progress');
    const bar = el('progress');
    bar.max = local.total || 1;
    // Checking and unpacking have no number of their own: the bar waits where the download ended.
    bar.value = Math.min(local.got || 0, local.total || 1);
    const text = local.step === 'checking' ? tr('voice.step.checking')
      : local.step === 'unpacking' ? tr('voice.step.unpacking')
      : tr('voice.step.downloading', { got: megabytes(local.got || 0), total: megabytes(local.total || 0) });
    wrap.append(bar, el('small', '', text));
    return wrap;
  }

  function localCard(s) {
    // A server from before providers answers with the model's state at the top only.
    const local = s.local || s;
    const chosen = (s.mode || (s.enabled ? 'local' : 'off')) === 'local';
    const row = el('div', 'cedar-set-integration');
    const main = el('div', 'cedar-set-integration-main');
    const side = el('div', 'cedar-set-integration-side');
    main.append(el('strong', '', tr('voice.local.title')));
    row.append(main, side);
    const parts = [row];
    if (local.state === 'unsupported') {
      main.append(el('small', '', tr('voice.unsupported')));
      side.append(badge(tr('voice.state.unsupported')));
      return parts;
    }
    main.append(el('small', '', local.custom ? tr('voice.custom') : tr('voice.what', { model: local.model?.label || '', author: local.model?.author || '' })));
    if (chosen && local.state === 'installing') {
      main.append(progress(local));
      side.append(badge(tr('voice.state.installing'), 'warn'), act(tr('voice.stopDownload'), () => choose('off')));
      poll = setTimeout(async () => { await refresh(); draw(); }, POLL_MS);
    } else if (chosen && local.state === 'failed') {
      side.append(badge(tr('voice.state.failed'), 'warn'), act(tr('voice.retry'), () => choose('local'), 'copy-btn primary'), act(tr('voice.turnOff'), () => choose('off')));
      parts.push(el('p', 'cedar-set-error', tr('voice.installFailed', { error: local.error || s.error || '' })));
    } else if (chosen) {
      side.append(badge(tr('voice.state.on'), 'ok'), act(tr('voice.turnOff'), () => choose('off')));
    } else {
      const first = !local.installed && !local.custom;
      side.append(act(first ? tr('voice.useLocalDownload', { size: megabytes(local.download_bytes || 0) }) : tr('voice.useLocal'), () => choose('local'), 'copy-btn primary'));
    }
    if (local.installed && !local.custom && local.state !== 'installing') side.append(act(tr('voice.remove'), removeDownload));
    if (!local.custom) {
      const lines = ['voice.note.local', 'voice.note.languages', 'voice.note.speed']
        .map((key) => tr(key, { count: String(local.model?.languages?.length || 0), size: megabytes(local.download_bytes || 0) }));
      if (local.model?.license) lines.push(tr('voice.note.license', { model: local.model.label, author: local.model.author, license: local.model.license, runtime: local.runtime || '' }));
      parts.push(notes(lines));
    }
    return parts;
  }

  // -- a provider --------------------------------------------------------------------------------

  function hostOf(address) {
    try { return new URL(address).hostname; } catch { return ''; }
  }

  function field(labelText, input) {
    const f = el('label', 'cedar-set-field');
    f.append(el('span', 'cedar-set-field-head', labelText), input);
    return f;
  }

  function input(value, placeholder, type = 'text') {
    const i = el('input');
    i.type = type;
    i.value = value || '';
    i.placeholder = placeholder || '';
    i.autocomplete = 'off';
    i.spellcheck = false;
    return i;
  }

  /** A command to copy, with a Copy button (as settings.js shows the ones of its guides). */
  function codeBlock(text) {
    const wrap = el('div', 'cedar-set-install-code');
    const pre = el('pre');
    pre.append(el('code', '', text));
    const copy = el('button', 'copy-btn', tr('voice.copy'));
    copy.type = 'button';
    copy.addEventListener('click', async () => {
      try {
        await navigator.clipboard.writeText(text);
        copy.textContent = tr('voice.copied');
      } catch { /* not over plain HTTP from another machine; the text can still be selected */ }
    });
    wrap.append(pre, copy);
    return wrap;
  }

  /** How to run Cohere Transcribe with vLLM, as its model card says (`preset.repo` on Hugging
   *  Face), down to what goes into the fields here. Open while that preset is chosen. */
  function cohereGuide(preset, f, open) {
    const port = (() => { try { return new URL(preset.base_url).port || '80'; } catch { return '8000'; } })();
    const guide = el('details', 'cedar-set-install');
    guide.open = open;
    guide.addEventListener('toggle', () => { f.guide = guide.open; });
    guide.append(el('summary', '', tr('voice.guide.title', { name: preset.name })));
    const steps = el('ol');
    const step = (text, command) => {
      const li = el('li');
      li.append(el('p', '', text));
      if (command) li.append(codeBlock(command));
      steps.append(li);
    };
    step(tr('voice.guide.start'), [
      `docker run -d --name cohere-asr --gpus all --ipc host -p ${port}:8000 \\`,
      '  -e VLLM_USE_V2_MODEL_RUNNER=1 \\',
      `  vllm/vllm-openai:cohere-asr-v2 ${preset.repo} \\`,
      `  --served-model-name ${preset.model} --trust-remote-code`,
    ].join('\n'));
    step(tr('voice.guide.wait'), 'docker logs -f cohere-asr');
    step(tr('voice.guide.test'), `curl -s localhost:${port}/v1/audio/transcriptions -F model=${preset.model} -F file=@speech.wav`);
    step(tr('voice.guide.fill', { address: preset.base_url, model: preset.model }));
    const more = el('p');
    const link = el('a', '', tr('voice.guide.more'));
    link.href = `https://huggingface.co/${preset.repo}`;
    link.target = '_blank';
    link.rel = 'noopener noreferrer';
    more.append(link);
    guide.append(steps, more);
    return guide;
  }

  const trimmed = (address) => String(address || '').trim().replace(/\/+$/, '');
  /** The preset the fields hold: its address and, where two share one, its model. */
  function presetOf(f) {
    const at = presets.filter((p) => p.base_url === trimmed(f.base_url));
    return at.find((p) => p.model === f.model) || (at.length === 1 ? at[0] : null);
  }

  /** Whether the saved server is one of the hosted providers, or the person's own. */
  function savedIsOwn(saved) {
    return Boolean(saved) && !providers.some((p) => p.base_url === saved.base_url);
  }

  /** The fields a server is named by, in either card; `f` is that card's form. */
  function serverForm(s, f, own) {
    const saved = s.remote;
    const known = own ? null : providers.find((p) => p.base_url === f.base_url);
    const preset = own ? presetOf(f) : null;
    const addressInput = input(f.base_url, own ? 'http://127.0.0.1:8000/v1' : 'https://…/v1', 'url');
    const address = field(tr('voice.remote.address'), addressInput);
    const model = input(f.model, known?.model || preset?.model || '');
    const keySaved = saved?.key_saved && saved.base_url === trimmed(f.base_url);
    const key = input(f.api_key, keySaved ? tr('voice.remote.keySaved') : own ? tr('voice.own.keyOptional') : '', 'password');
    addressInput.addEventListener('input', () => { f.base_url = addressInput.value.trim(); });
    // Another address is another server: its preset, hint and guide follow once it is typed.
    if (own) addressInput.addEventListener('change', draw);
    model.addEventListener('input', () => { f.model = model.value.trim(); });
    key.addEventListener('input', () => { f.api_key = key.value.trim(); });

    const fields = el('div', 'cedar-set-fields');
    const parts = [];
    if (own) {
      if (presets.length) {
        const bar = el('div', 'cedar-set-presets');
        bar.append(el('span', '', tr('voice.own.presets')));
        for (const p of presets) {
          const b = el('button', `settings-ghost${p === preset ? ' chosen' : ''}`, p.name);
          b.type = 'button';
          b.setAttribute('aria-pressed', String(p === preset));
          b.addEventListener('click', () => {
            f.base_url = p.base_url;
            f.model = p.model || '';
            f.guide = undefined;
            draw();
          });
          bar.append(b);
        }
        parts.push(bar);
      }
      fields.append(address, field(tr('voice.remote.model'), model), field(tr('voice.remote.key'), key));
      parts.push(fields, el('small', 'cedar-set-field-note', preset?.hint ? tr(preset.hint) : tr('voice.own.about')));
      // The guide is always in reach; it opens by itself under a Cohere preset.
      const guided = preset?.repo ? preset : presets.find((p) => p.repo);
      if (guided) parts.push(cohereGuide(guided, f, f.guide ?? Boolean(preset?.repo)));
    } else {
      const pick = el('select');
      for (const p of providers) pick.append(new Option(p.name, p.base_url));
      pick.append(new Option(tr('voice.remote.other'), OTHER));
      pick.value = known ? known.base_url : OTHER;
      pick.addEventListener('change', () => {
        const p = providers.find((x) => x.base_url === pick.value);
        f.base_url = p ? p.base_url : '';
        f.model = p?.model || '';
        draw();
      });
      fields.append(field(tr('voice.remote.provider'), pick), field(tr('voice.remote.model'), model), field(tr('voice.remote.key'), key));
      parts.push(fields);
      if (!known) parts.push(address);
    }

    const chosenHere = s.mode === 'remote' && savedIsOwn(saved) === own;
    const save = act(chosenHere ? tr('voice.remote.save') : own ? tr('voice.own.use') : tr('voice.remote.use'), () => {
      const base_url = trimmed(f.base_url);
      if (!base_url || !f.model) throw new Error(tr('voice.remote.incomplete'));
      const body = { base_url, model: f.model };
      if (f.api_key) body.api_key = f.api_key;
      return choose('remote', body);
    }, 'copy-btn primary');
    const bar = el('div', 'cedar-set-inline');
    bar.append(save);
    if (known?.docs) {
      const link = el('a', '', tr('voice.remote.docs', { name: known.name }));
      link.href = known.docs;
      link.target = '_blank';
      link.rel = 'noopener noreferrer';
      bar.append(link);
    }
    parts.push(bar);
    return parts;
  }

  /** A card's heading row: its title, what it is, and On with Turn off while it is the choice. */
  function cardHead(s, title, what, own) {
    const saved = s.remote;
    const chosen = s.mode === 'remote' && savedIsOwn(saved) === own;
    const row = el('div', 'cedar-set-integration');
    const main = el('div', 'cedar-set-integration-main');
    const side = el('div', 'cedar-set-integration-side');
    main.append(el('strong', '', title));
    main.append(el('small', '', chosen ? tr('voice.remote.using', { model: saved.model, host: saved.host }) : what));
    if (chosen) side.append(badge(tr('voice.state.on'), 'ok'), act(tr('voice.turnOff'), () => choose('off')));
    row.append(main, side);
    return row;
  }

  /** A hosted provider: one of the list, or another company's address. */
  function remoteCard(s) {
    const saved = s.remote;
    // Nothing of a provider saved: the first of the list, with the model it suggests.
    forms.hosted ??= saved && !savedIsOwn(saved) ? { base_url: saved.base_url, model: saved.model, api_key: '' }
      : { base_url: providers[0]?.base_url || '', model: providers[0]?.model || '', api_key: '' };
    const parts = [cardHead(s, tr('voice.remote.title'), tr('voice.remote.what'), false), ...serverForm(s, forms.hosted, false)];
    const host = hostOf(forms.hosted.base_url) || tr('voice.remote.theProvider');
    const lines = [tr('voice.remote.note.sent', { host }), tr('voice.remote.note.private'), tr('voice.remote.note.key')];
    if (s.storage === false) lines.push(tr('voice.remote.note.noStorage'));
    parts.push(notes(lines));
    return parts;
  }

  /** A speech server the person runs, on this computer or another of theirs, as Settings →
   *  Models has one for the chat model: presets, and how to start Cohere Transcribe. */
  function ownCard(s) {
    const saved = s.remote;
    // Nothing of one's own saved: the first preset (Cohere Transcribe 2).
    forms.own ??= savedIsOwn(saved) ? { base_url: saved.base_url, model: saved.model, api_key: '' }
      : { base_url: presets[0]?.base_url || '', model: presets[0]?.model || '', api_key: '' };
    const parts = [cardHead(s, tr('voice.own.title'), tr('voice.own.what'), true), ...serverForm(s, forms.own, true)];
    const lines = [tr('voice.own.note.where')];
    if (s.storage === false) lines.push(tr('voice.remote.note.noStorage'));
    parts.push(notes(lines));
    return parts;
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
    const parts = [];
    if (s.state === 'ready') {
      parts.push(el('p', 'cedar-set-note', canRecord() ? tr('voice.howTo', { seconds: String(s.max_seconds) }) : tr('voice.needsHttps')));
    }
    parts.push(...localCard(s));
    // A server from before providers has none to offer.
    if ('mode' in s) parts.push(...remoteCard(s), ...ownCard(s));
    if (s.tool !== false) parts.push(el('p', 'cedar-set-note', tr('voice.note.agent')));
    section.replaceChildren(...parts);
    shell()?.refresh('voice');
  }

  /** Shows one half of the page and marks it in the switch. */
  function showHalf(which) {
    half = which;
    const page = document.getElementById('voice-section');
    for (const part of page?.querySelectorAll('[data-half]') || []) part.hidden = part.dataset.half !== which;
    for (const b of page?.querySelectorAll('[data-shows]') || []) b.setAttribute('aria-checked', String(b.dataset.shows === which));
  }

  /** Opens the page at one half: 'in' (speech to text) or 'out' (text to speech). */
  function openPage(which) {
    showHalf(which);
    shell()?.go('voice');
  }

  /** The switch between the two halves. */
  function halves() {
    const bar = el('div', 'cedar-notify-seg cedar-voice-halves');
    bar.setAttribute('role', 'radiogroup');
    bar.setAttribute('aria-label', tr('voice.label'));
    for (const [which, text] of [['in', tr('voice.half.in')], ['out', tr('tts.label')]]) {
      const b = el('button', 'cedar-notify-seg-item', text);
      b.type = 'button';
      b.dataset.shows = which;
      b.setAttribute('role', 'radio');
      b.addEventListener('click', () => showHalf(which));
      bar.append(b);
    }
    return bar;
  }

  async function renderPage(page) {
    section = page;
    if (typeof cedarTts !== 'undefined') {
      section = el('div', 'cedar-voice-half');
      section.dataset.half = 'in';
      const out = el('div', 'cedar-voice-half');
      out.dataset.half = 'out';
      page.replaceChildren(halves(), section, out);
      showHalf(half);
      cedarTts.render(out);
    }
    forms.hosted = null;
    forms.own = null;
    section.replaceChildren(el('p', 'cedar-set-note', tr('voice.checking')));
    const servers = fetch('/model-servers.json').then((r) => r.json()).catch(() => ({}));
    await refresh();
    providers = (await servers).speech_providers || [];
    presets = (await servers).speech_presets || [];
    draw();
  }

  function summary() {
    if (!status) return null;
    if (status.mode === 'remote' && status.remote) return status.remote.host;
    if (status.state === 'ready') return status.mode ? tr('voice.summary.local') : tr('voice.state.on');
    if (status.state === 'installing') return { text: tr('voice.state.installing'), kind: '' };
    if (status.state === 'failed') return { text: tr('voice.state.failed'), kind: 'warn' };
    // Nobody dictates, but text may be read aloud: the page is not off then.
    if (typeof cedarTts !== 'undefined' && cedarTts.summary()) return cedarTts.summary();
    return { text: tr('voice.state.off'), kind: '' };
  }

  function bind() {
    bindButton();
    // Opening or leaving a private chat shows or hides the microphone (see heldBack).
    new MutationObserver(sync).observe(document.body, { attributes: true, attributeFilter: ['class'] });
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
        id: 'voice', label: tr('voice.label'), title: tr('voice.label'),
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

  return { init, refresh, toWav, openPage };
})();
