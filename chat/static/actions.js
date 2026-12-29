'use strict';

// Actions, shared by every UI: what the person showed Cedar how to do. When Cedar can't do
// something, they record their screen (or one window) while they do it themselves; the
// recording is made small here in the page, a model that can watch it writes the steps, and the
// person reads, corrects and saves them. Later runs read the steps back (cedar's `saved_actions`
// tool), so what Cedar couldn't do once it can do from then on. This is one page, drawn over the
// chat and addressed by the hash, like the Agents page:
//
//   #/actions              every saved action
//   #/actions/new          the recorder (?goal=<text> says what is about to be shown, as the
//                          card of something Cedar couldn't do hands it over)
//   #/actions/<id>         one action: its steps, its site and the passwords stored with it
//
// A recording never leaves the page as it was made:
//
//   - It is captured small: at most 1600 pixels a side, a few frames a second, a low bit rate.
//   - When it stops, the page plays it through once, fast, and keeps the frames in which the
//     screen changed (and the last one before each change, which shows what was typed).
//   - What goes to the server is the small video, for a model that takes video, or else those
//     frames, for a model that takes images. It is sent once, for the steps, and not kept.
//
// A password typed in a recording shows as dots, and the steps never hold one. The person can
// store it with the action: it is encrypted on the server, the model never reads it, and the
// browser tool types it only on the action's own site.
//
// Each app hands over its own helpers through cedarActions.init(), calls cedarActions.start()
// once the access token is known, and asks cedarActions.route() in its router (beside
// cedarAgents.route()), which says whether the hash was one of the above:
//
//   api(method, path, body) -> Promise<json>   the app's /api client (sends the access token)
//   toast(message)                             a short notice

const cedarActions = (() => {
  const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
  /** How the screen is captured: small enough to send, sharp enough to read. */
  const CAPTURE = { maxSide: 1600, frameRate: 5, bitsPerSecond: 450_000 };
  /**
   * The frames kept of a recording: their size, and how different two must be. A frame is
   * compared as a grid of `sigW` by `sigH` cells; a cell counts as different when a colour moved by
   * more than `cell` (of 255), which the noise of a compressed video doesn't reach. `changed`
   * different cells make a new picture (a page, a dialog, a list that opened), kept once it has
   * stood for `settleMs`, so a page half drawn is not; more than `settled` cells since the last
   * frame kept mean something small happened: text typed into a field, the pointer on a button.
   * A change that never comes to rest (a video on the page) is kept after `restlessMs`. What is
   * kept is at most `maxSide` pixels a side, and at most one frame per `everyMs` of the recording
   * (see `spaced`).
   */
  const FRAME = { maxSide: 1200, everyMs: 1000, quality: 0.72, sigW: 96, sigH: 54, cell: 14, changed: 12, settled: 2, settleMs: 400, gapMs: 100, restlessMs: 1500, seekStepMs: 250, maxSeeks: 480 };
  const PLAYBACK_RATES = [8, 4, 2];
  const MIME_TYPES = ['video/webm;codecs=vp9', 'video/webm;codecs=vp8', 'video/webm', 'video/mp4'];
  const ICONS = {
    back: '<path fill="currentColor" stroke="none" d="M8.58 13.43 14.01 18.86 11.98 20.88 3.12 12.02 12.02 3.12 14.05 5.14 8.58 10.6H20.88V13.43Z"/>',
    action: '<path fill="currentColor" stroke="none" d="M11.84 18.55Q9.15 18.49 7.3 16.59Q5.45 14.68 5.45 12Q5.45 9.26 7.35 7.35Q9.26 5.45 12 5.45Q14.68 5.45 16.58 7.3Q18.48 9.15 18.55 11.84L15.67 10.99Q15.32 9.78 14.33 8.98Q13.33 8.19 12 8.19Q10.42 8.19 9.3 9.3Q8.19 10.42 8.19 12Q8.19 13.31 8.97 14.31Q9.75 15.32 10.98 15.67ZM13.06 22.59Q12.79 22.62 12.53 22.63Q12.27 22.64 12 22.64Q9.8 22.64 7.86 21.81Q5.92 20.97 4.48 19.52Q3.03 18.08 2.19 16.14Q1.36 14.2 1.36 11.99Q1.36 9.79 2.19 7.85Q3.03 5.92 4.48 4.48Q5.92 3.03 7.86 2.19Q9.8 1.36 12.01 1.36Q14.22 1.36 16.15 2.19Q18.08 3.03 19.53 4.47Q20.97 5.92 21.81 7.85Q22.64 9.78 22.64 12Q22.64 12.27 22.63 12.54Q22.62 12.8 22.59 13.07L19.91 12.27V12Q19.91 8.7 17.6 6.4Q15.3 4.09 12 4.09Q8.7 4.09 6.4 6.4Q4.09 8.7 4.09 12Q4.09 15.3 6.4 17.6Q8.7 19.91 12 19.91Q12.06 19.91 12.12 19.91Q12.17 19.91 12.24 19.91ZM20.61 22.69 16.3 18.36 15.04 22.15 12 12 22.15 15.04 18.36 16.3 22.69 20.61Z"/>',
    screen: '<path fill="currentColor" stroke="none" d="M7.31 21.76V18.93H9.36V16.88H1.12V2.25H22.88V16.88H14.64V18.93H16.69V21.76Z"/>',
    window: '<path fill="currentColor" stroke="none" d="M1.12 20.85V3.15H22.88V20.85ZM3.95 18.02H20.05V8.12H3.95Z"/>',
    lock: '<path fill="currentColor" stroke="none" d="M3.15 23.12V7.44H6.31V5.61Q6.31 3.21 7.97 1.54Q9.63 -.14 12 -.14Q14.37 -.14 16.03 1.54Q17.69 3.21 17.69 5.61V7.44H20.85V23.12ZM14.3 15.32Q14.3 14.37 13.62 13.7Q12.95 13.03 12 13.03Q11.04 13.03 10.37 13.7Q9.7 14.38 9.7 15.33Q9.7 16.28 10.38 16.95Q11.05 17.62 12 17.62Q12.96 17.62 13.63 16.95Q14.3 16.27 14.3 15.32ZM9.14 7.44H14.86V5.61Q14.86 4.41 14.03 3.55Q13.19 2.69 12 2.69Q10.8 2.69 9.97 3.55Q9.14 4.41 9.14 5.61Z"/>',
  };

  let deps = null;
  let page = null;       // the page's elements, built on first use
  let started = false;
  let info = { supported: true, actions: [], limits: {}, recording: {}, secrets: false, enabled: true, browser: true, computer: null };
  let view = 0;          // bumped on every render, so a slow step can't draw into a newer view
  let lastChat = '';     // the hash to go back to
  let session = null;    // the recording being made: { stream, recorder, timer, ... }
  let handed = null;     // steps to review and save without a recording (see fromSteps)
  let appHolds = false;  // the Cedar app keeps a finished recording for this page (see captureInApp)

  // -- helpers -----------------------------------------------------------------------------------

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

  function link(label, href, className) {
    const a = el('a', className, label);
    a.href = href;
    return a;
  }

  function icon(name) {
    const span = el('span', 'cedar-ag-icon');
    span.innerHTML = `<svg viewBox="0 0 24 24" aria-hidden="true">${ICONS[name] || ICONS.action}</svg>`;
    return span;
  }

  function field(label, control, help) {
    const f = el('label', 'cedar-ag-field');
    f.append(el('span', '', label), control);
    if (help) f.append(el('small', 'cedar-act-hint', help));
    return f;
  }

  function input(value, { type = 'text', max, placeholder } = {}) {
    const i = el('input');
    i.type = type;
    if (max) i.maxLength = max;
    if (placeholder) i.placeholder = placeholder;
    i.value = value || '';
    return i;
  }

  const clock = (ms) => `${Math.floor(ms / 60000)}:${String(Math.floor(ms / 1000) % 60).padStart(2, '0')}`;
  /** A size in megabytes with one decimal; anything there is counts as at least 0.1. */
  const megabytes = (bytes) => Math.max(bytes ? 0.1 : 0, bytes / (1 << 20)).toLocaleString(cedarI18n.locale, { maximumFractionDigits: 1, minimumFractionDigits: 1 });
  /** The decoded size of a base64 string. */
  const base64Bytes = (data) => Math.floor(data.length * 3 / 4);
  const canRecord = () => !!(navigator.mediaDevices?.getDisplayMedia && window.MediaRecorder);
  /**
   * Whether the Cedar app records for this page: its window on a Mac can't share the screen as
   * a browser does, so the app does it with the system's own recorder and says so (see
   * `captureInApp`).
   */
  const appRecords = () => !canRecord() && window.__CEDAR_DESKTOP_RECORDER__ === true;

  // -- the page ----------------------------------------------------------------------------------

  function build() {
    // The Agents page's shell and classes (agents.css), which every UI loads.
    const root = el('section', 'cedar-ag-page cedar-act-page');
    root.id = 'actions-page';
    root.hidden = true;
    root.setAttribute('aria-labelledby', 'actions-page-title');
    const wrap = el('div', 'cedar-ag-wrap');
    const top = el('div', 'cedar-ag-top');
    const back = button('', () => leave(), 'cedar-ag-back');
    back.innerHTML = `<svg viewBox="0 0 24 24" aria-hidden="true">${ICONS.back}</svg>`;
    back.append(el('span', '', tr('actions.back')));
    top.append(back);
    const body = el('div', 'cedar-ag-body');
    wrap.append(top, body);
    root.append(wrap);
    document.body.append(root);
    return { root, body, top };
  }

  const ownHash = (hash) => /^#\/(actions|agents|knows)(\/|\?|$)/.test(hash || '');

  /** Back to the chat that was open (or a new one). */
  function leave() {
    location.hash = lastChat && !ownHash(lastChat) ? lastChat : '#/';
  }

  function show() {
    page ??= build();
    if (page.root.hidden) {
      page.root.hidden = false;
      page.root.scrollTop = 0;
    }
  }

  function hide() {
    view++;
    stopCapture();
    if (page) page.root.hidden = true;
  }

  function heading(title, ...beside) {
    const head = el('div', 'cedar-ag-head');
    const h1 = el('h1', '', title);
    h1.id = 'actions-page-title';
    head.append(h1, ...beside);
    return head;
  }

  function crumb() {
    page.top.append(link(tr('actions.all'), '#/actions', 'cedar-ag-back'));
  }

  /**
   * Handle the hash if it is one of the page's, and say whether it was. Each app's router asks
   * this, and shows its own view only when neither this page nor the Agents page took the hash.
   */
  function route() {
    const m = location.hash.match(/^#\/actions(?:\/([^?]*))?(?:\?(.*))?$/);
    if (!m || !deps) {
      hide();
      if (!ownHash(location.hash)) lastChat = location.hash;
      return false;
    }
    const part = (m[1] || '').split('/').filter(Boolean)[0] || '';
    const query = new URLSearchParams(m[2] || '');
    view++;
    stopCapture();
    show();
    page.root.scrollTop = 0;
    page.top.replaceChildren(page.top.firstElementChild);
    if (part === 'new') viewNew(query.get('goal') || '');
    else if (UUID.test(part)) viewAction(part);
    else viewList();
    return true;
  }

  // -- every action ------------------------------------------------------------------------------

  /** Fetch the actions and what this server can do with a recording; keep the sidebar link current. */
  async function load() {
    if (!deps) return false;
    try {
      const data = await deps.api('GET', '/actions');
      info = { supported: data.supported !== false, actions: data.actions || [], limits: data.limits || {}, recording: data.recording || {}, secrets: !!data.secrets, enabled: data.enabled !== false, browser: data.browser !== false, computer: data.computer || null };
    } catch { return false; }
    renderNav();
    return true;
  }

  function renderNav() {
    // The button on every exchange (see `button`) shows only where there are actions to make.
    if (info.supported && info.enabled) document.documentElement.dataset.actions = '';
    else delete document.documentElement.dataset.actions;
    for (const nav of document.querySelectorAll('[data-actions-nav]')) {
      nav.hidden = !info.supported;
      const count = nav.querySelector('.cedar-ag-count');
      if (count) count.textContent = info.actions.length ? String(info.actions.length) : '';
    }
  }

  /** Why nothing here can watch a recording, or '' when something can. */
  function cannotWatch() {
    return info.recording.video || info.recording.frames ? '' : tr('actions.noModel');
  }

  /**
   * Why an action carried out with `runsOn` (browser, computer, own_computer) can't be on this
   * server, as a message key, or '' when it can. `info.computer` is what the computer tool
   * works here: 'container', 'own' (the server's own computer), or null without the tool.
   */
  function cannotRun(runsOn) {
    if (runsOn === 'own_computer') {
      if (info.computer === 'own') return '';
      return info.computer ? 'actions.form.cannot.ownComputerContainer' : 'actions.form.cannot.ownComputer';
    }
    if (runsOn === 'computer') return info.computer ? '' : 'actions.form.cannot.computer';
    return info.browser || info.computer ? '' : 'actions.form.noBrowser';
  }

  function card(a) {
    const c = link('', `#/actions/${a.id}`, 'cedar-ag-card');
    const title = el('div', 'cedar-ag-card-title');
    title.append(el('span', '', a.title));
    const meta = el('div', 'cedar-ag-meta');
    if (a.site) meta.append(el('span', '', a.site));
    if (a.app) meta.append(el('span', '', a.app));
    if (cannotRun(a.runs_on)) meta.append(el('span', 'cedar-act-locked', tr('actions.cannotRunHere')));
    meta.append(el('span', '', tr('actions.steps', { count: a.steps.length })));
    if (a.secrets.some((s) => s.saved)) meta.append(el('span', 'cedar-act-locked', tr('actions.passwordStored')));
    meta.append(el('span', '', a.uses ? tr('actions.used', { count: a.uses }) : tr('actions.unused')));
    c.append(icon('action'), title);
    if (a.summary) c.append(el('div', 'cedar-ag-sub', a.summary));
    c.append(meta);
    return c;
  }

  async function viewList() {
    const current = view;
    const draw = () => {
      const body = page.body;
      body.replaceChildren(heading(tr('actions.title'), link(tr('actions.record'), '#/actions/new', 'primary')), el('p', 'cedar-ag-intro', tr('actions.intro')));
      if (!info.supported) { body.append(el('div', 'cedar-ag-empty', tr('actions.unsupported'))); return; }
      if (!info.enabled) body.append(el('div', 'cedar-ag-box warn', tr('actions.off')));
      if (!info.actions.length) {
        const empty = el('div', 'cedar-ag-empty');
        empty.append(el('div', '', tr('actions.empty')), link(tr('actions.record'), '#/actions/new', 'primary'));
        body.append(empty);
        return;
      }
      const cards = el('div', 'cedar-ag-cards');
      for (const a of [...info.actions].reverse()) cards.append(card(a));
      body.append(cards);
    };
    if (started) draw(); else page.body.replaceChildren(heading(tr('actions.title')), el('p', 'cedar-ag-note', tr('actions.loading')));
    const ok = await load();
    if (current !== view) return;
    if (ok) draw(); else page.body.append(el('div', 'cedar-ag-error', tr('actions.loadFailed')));
  }

  // -- capturing the screen -------------------------------------------------------------------------

  /** Stop a capture under way and let go of its screen share. */
  function stopCapture() {
    // A recording the app still keeps for a view that is being left: it can delete it.
    if (!session && appHolds) {
      appHolds = false;
      cedarAskApp('/__cedar-app/record/cancel');
    }
    if (!session) return;
    const s = session;
    session = null;
    clearInterval(s.timer);
    if (s.native) { cedarAskApp('/__cedar-app/record/cancel'); return; }
    try { if (s.recorder?.state !== 'inactive') s.recorder.stop(); } catch { /* already stopped */ }
    for (const track of s.stream?.getTracks() || []) track.stop();
  }

  /**
   * Record the screen, or the window or tab the person picks in the browser's own dialog, until
   * `stopped` resolves, they end the share, or the longest recording is reached. `surface` is
   * what the dialog offers first. Resolves to { blob, durationMs }.
   */
  async function capture(surface, onTick, stopped) {
    const stream = await navigator.mediaDevices.getDisplayMedia({
      video: { displaySurface: surface, frameRate: { ideal: CAPTURE.frameRate, max: CAPTURE.frameRate * 2 }, width: { max: CAPTURE.maxSide }, height: { max: CAPTURE.maxSide } },
      audio: false,
      monitorTypeSurfaces: 'include',
      selfBrowserSurface: 'exclude',
    });
    const mimeType = MIME_TYPES.find((t) => MediaRecorder.isTypeSupported(t));
    const recorder = new MediaRecorder(stream, { ...(mimeType ? { mimeType } : {}), videoBitsPerSecond: CAPTURE.bitsPerSecond });
    const chunks = [];
    const startedAt = Date.now();
    const maxMs = (info.limits.recording_seconds || 600) * 1000;
    const mine = { stream, recorder, timer: null };
    session = mine;
    return new Promise((resolve, reject) => {
      const stop = () => { if (recorder.state !== 'inactive') recorder.stop(); };
      recorder.addEventListener('dataavailable', (e) => { if (e.data?.size) chunks.push(e.data); });
      recorder.addEventListener('error', (e) => reject(e.error || new Error(tr('actions.rec.failed'))));
      recorder.addEventListener('stop', () => {
        clearInterval(mine.timer);
        for (const track of stream.getTracks()) track.stop();
        const cancelled = session !== mine;
        if (!cancelled) session = null;
        const type = (recorder.mimeType || mimeType || 'video/webm').split(';')[0];
        if (cancelled) reject(Object.assign(new Error('cancelled'), { cancelled: true }));
        else resolve({ blob: new Blob(chunks, { type }), durationMs: Date.now() - startedAt });
      });
      // The browser's own "Stop sharing" ends the recording too.
      for (const track of stream.getVideoTracks()) track.addEventListener('ended', stop);
      stopped.then(stop);
      mine.timer = setInterval(() => {
        const elapsed = Date.now() - startedAt;
        onTick(elapsed, maxMs);
        if (elapsed >= maxMs) stop();
      }, 500);
      recorder.start(1000);
      onTick(0, maxMs);
    });
  }

  /**
   * Have the Cedar app record the entire screen (desktop/src/recorder.rs), with the same result
   * as `capture`. The page asks by sending the window to /__cedar-app/record/…, which the app
   * catches, and hears back as `cedar-recorder` events: `recording`, then after a stop `done`
   * with an address to fetch the recording from, once; or `failed` with a reason, of which
   * `permission` means macOS hasn't allowed Cedar to record the screen yet.
   */
  function captureInApp(onTick, stopped, display) {
    const maxMs = (info.limits.recording_seconds || 600) * 1000;
    const mine = { native: true, timer: null };
    session = mine;
    return new Promise((resolve, reject) => {
      let startedAt = 0;
      let noAnswer = null;
      const settle = (how, value) => {
        window.removeEventListener('cedar-recorder', on);
        clearInterval(mine.timer);
        clearTimeout(noAnswer);
        if (session === mine) session = null;
        how(value);
      };
      const on = async (e) => {
        const d = e.detail || {};
        if (d.state === 'recording') {
          clearTimeout(noAnswer);
          startedAt = Date.now();
          onTick(0, maxMs);
          mine.timer = setInterval(() => onTick(Date.now() - startedAt, maxMs), 500);
        } else if (d.state === 'stopping') {
          clearInterval(mine.timer);
        } else if (d.state === 'done') {
          clearInterval(mine.timer);
          // A recording of the whole screen is megabytes a second: far too much to take over
          // in one piece. It stays with the app, which serves it like a web server would, and
          // this stands in for the Blob a recording made here is: its address, size and type.
          appHolds = true;
          settle(resolve, {
            blob: { remote: d.url, size: d.bytes || 0, type: d.media_type || 'video/quicktime' },
            durationMs: (d.seconds || 0) * 1000 || Date.now() - startedAt,
          });
        } else if (d.state === 'failed') {
          settle(reject, Object.assign(new Error(d.message || tr('actions.rec.failed')), { reason: d.reason, detail: d.message || '' }));
        } else if (d.state === 'cancelled') {
          settle(reject, Object.assign(new Error('cancelled'), { cancelled: true }));
        }
      };
      window.addEventListener('cedar-recorder', on);
      // An app that never answers is one from before it could record.
      noAnswer = setTimeout(() => settle(reject, new Error(tr('actions.rec.failed'))), 10000);
      stopped.then(() => { if (session === mine) cedarAskApp('/__cedar-app/record/stop'); });
      cedarAskApp(`/__cedar-app/record/start?max=${Math.round(maxMs / 1000)}${display == null ? '' : `&display=${encodeURIComponent(display)}`}`);
    });
  }

  /**
   * The displays the Cedar app can record: `[{ id, name, width, height, main }]`, the main one
   * first. Empty when the app doesn't say (one from before it could), which leaves it the main.
   */
  function appDisplays() {
    return new Promise((resolve) => {
      const done = (list) => { window.removeEventListener('cedar-recorder', on); clearTimeout(timer); resolve(list); };
      const on = (e) => { if (e.detail?.state === 'displays') done(Array.isArray(e.detail.displays) ? e.detail.displays : []); };
      const timer = setTimeout(() => done([]), 1500);
      window.addEventListener('cedar-recorder', on);
      cedarAskApp('/__cedar-app/record/displays');
    });
  }

  // -- making a recording small ------------------------------------------------------------------

  /**
   * How many cells of two signatures differ (see FRAME). A signature is a small picture's RGBA
   * bytes; a cell differs when any of its colours does, so two screens that are equally bright
   * but not the same colour still count as two.
   */
  function difference(a, b) {
    let cells = 0;
    for (let i = 0; i < a.length; i += 4) {
      if (Math.abs(a[i] - b[i]) > FRAME.cell || Math.abs(a[i + 1] - b[i + 1]) > FRAME.cell || Math.abs(a[i + 2] - b[i + 2]) > FRAME.cell) cells++;
    }
    return cells;
  }

  /** Until the page is in front: a video in a background tab isn't played or drawn reliably. */
  function visible() {
    if (document.visibilityState === 'visible') return Promise.resolve();
    return new Promise((resolve) => {
      const on = () => { if (document.visibilityState === 'visible') { document.removeEventListener('visibilitychange', on); resolve(); } };
      document.addEventListener('visibilitychange', on);
    });
  }

  /**
   * The frames of `blob` (a video the browser can play) in which the screen changed, as
   * [{ at_ms, media_type, data }] with base64 JPEGs, at most `maxFrames`. The video is played
   * through once, fast and muted. A new picture is kept once it has stood still for a moment,
   * so no frame shows a page half drawn; and the frame just before a change is kept if anything
   * small had happened in it (what was typed, where the pointer was when it clicked). Rejects if
   * the video can't be played.
   */
  async function keyFrames(blob, { maxFrames, maxBytes, onProgress, durationMs, sweep = false }) {
    await visible();
    const video = el('video');
    video.muted = true;
    video.playsInline = true;
    video.preload = 'auto';
    // A recording the app holds (see `captureInApp`) is played from the app's address, piece by
    // piece; its frames may only be drawn and read back if the video was asked for this way.
    if (blob.remote) video.crossOrigin = 'anonymous';
    const url = blob.remote || URL.createObjectURL(blob);
    try {
      await new Promise((resolve, reject) => {
        video.addEventListener('loadeddata', resolve, { once: true });
        video.addEventListener('error', () => reject(new Error(tr('actions.rec.unplayable'))), { once: true });
        video.src = url;
      });
      const side = Math.max(video.videoWidth, video.videoHeight);
      if (!side) throw new Error(tr('actions.rec.unplayable'));
      const scale = Math.min(1, FRAME.maxSide / side);
      const size = [Math.max(1, Math.round(video.videoWidth * scale)), Math.max(1, Math.round(video.videoHeight * scale))];
      const canvas = () => Object.assign(el('canvas'), { width: size[0], height: size[1] });
      let cur = { canvas: canvas(), sig: null, at: 0 };
      let prev = { canvas: canvas(), sig: null, at: 0 };
      const small = Object.assign(el('canvas'), { width: FRAME.sigW, height: FRAME.sigH });
      const smallCtx = small.getContext('2d', { willReadFrequently: true });
      const frames = [];
      let kept = null;      // the signature of the last frame kept
      let since = 0;        // when the picture before the previous sample's was last seen, in the video's time
      let before = false;   // the frame before the change under way has been kept
      let changing = null;  // when the change under way began
      let lastAt = -Infinity;
      let samples = 0;      // how many pictures were looked at
      let distinct = 0;     // how many of them differed from the one before
      const reset = () => {
        frames.length = 0;
        kept = null; since = 0; before = false; changing = null; lastAt = -Infinity;
        samples = 0; distinct = 0;
        cur.sig = prev.sig = null;
      };
      const keep = (frame, score) => {
        const data = frame.canvas.toDataURL('image/jpeg', FRAME.quality).split(',')[1] || '';
        if (data) frames.push({ at_ms: Math.round(frame.at), media_type: 'image/jpeg', data, score });
      };
      const sample = (mediaTime) => {
        const at = (Number.isFinite(mediaTime) ? mediaTime : video.currentTime) * 1000;
        if (at - lastAt < FRAME.gapMs) return;
        lastAt = at;
        cur.canvas.getContext('2d').drawImage(video, 0, 0, size[0], size[1]);
        smallCtx.drawImage(cur.canvas, 0, 0, FRAME.sigW, FRAME.sigH);
        const sig = smallCtx.getImageData(0, 0, FRAME.sigW, FRAME.sigH).data;
        samples += 1;
        if (!prev.sig || difference(sig, prev.sig) > 0) distinct += 1;
        cur.sig = sig;
        cur.at = at;
        if (!kept) {
          keep(cur, Infinity);
          kept = sig;
          since = at;
        } else {
          const change = difference(sig, kept);
          // How long the previous picture stood: from the last sight of the one before it until
          // now, since playing fast may show only one frame of it. (A blinking caret is no new
          // picture.)
          if (difference(sig, prev.sig) > 1) {
            const was = difference(prev.sig, kept);
            if (was >= FRAME.changed && at - since >= FRAME.settleMs) {
              // The previous picture was new and stood still: a state of the screen.
              keep(prev, was);
              kept = prev.sig;
              before = false;
              changing = null;
            } else if (!before && was > FRAME.settled && was < FRAME.changed && change >= FRAME.changed) {
              // Something small had happened (text typed, the pointer on a button) and now the
              // screen changes: what it looked like right before.
              keep(prev, FRAME.changed + was);
              before = true;
            }
            since = prev.at;
          }
          // A change that never comes to rest (something playing on the page) is kept anyway.
          if (difference(sig, kept) < FRAME.changed) {
            changing = null;
          } else {
            changing ??= at;
            if (at - changing > FRAME.restlessMs) {
              keep(cur, change);
              kept = sig;
              changing = null;
              before = false;
            }
          }
        }
        [cur, prev] = [prev, cur];
        if (durationMs) onProgress?.(Math.min(1, at / durationMs));
      };
      const total = Number.isFinite(video.duration) && video.duration > 0 ? video.duration * 1000 : durationMs || 0;
      if (!sweep) await play();
      // Playing fast is quick, but not every browser shows the frames of a video it plays fast:
      // in the Mac app's window (WebKit) an eleven-second recording gave one picture. When
      // playing gave fewer than two pictures a second, or only one picture in all, the video is
      // gone through again by seeking, which shows each moment for sure.
      if (sweep || (total > 2000 && (samples < total / 500 || distinct <= 1))) {
        reset();
        await seekThrough(total);
      }
      // What the screen ended on.
      if (kept && prev.sig && difference(prev.sig, kept) > FRAME.settled) keep(prev, Infinity);
      onProgress?.(1);
      return thin(spaced(frames, FRAME.everyMs), maxFrames, maxBytes);

      function play() {
        return new Promise((resolve, reject) => {
          let done = false;
          let watchdog = null;
          let stalledAt = -1;
          let stalledFor = 0;
          const tick = video.requestVideoFrameCallback ? 500 : 40;
          const finish = () => {
            if (done) return;
            done = true;
            clearInterval(watchdog);
            video.pause();
            resolve();
          };
          video.addEventListener('ended', finish, { once: true });
          video.addEventListener('error', () => (frames.length ? finish() : reject(new Error(tr('actions.rec.unplayable')))), { once: true });
          const onFrame = (_now, frame) => { if (done) return; sample(frame?.mediaTime); video.requestVideoFrameCallback(onFrame); };
          if (video.requestVideoFrameCallback) video.requestVideoFrameCallback(onFrame);
          // Without per-frame callbacks the timer samples; with them it only notices a stall.
          watchdog = setInterval(() => {
            if (!video.requestVideoFrameCallback) sample();
            if (video.currentTime !== stalledAt) { stalledAt = video.currentTime; stalledFor = 0; return; }
            // No progress: over, or stuck (a file that ends without saying so).
            stalledFor += tick;
            if (video.ended || video.paused || stalledFor >= 3000) finish();
          }, tick);
          for (const rate of PLAYBACK_RATES) {
            try { video.playbackRate = rate; break; } catch { /* this browser plays slower */ }
          }
          video.play().catch(reject);
        });
      }

      // Each moment `seekStepMs` apart (further apart in a long video), from start to end.
      async function seekThrough(totalMs) {
        if (!totalMs) return;
        video.pause();
        const step = Math.max(FRAME.seekStepMs, totalMs / FRAME.maxSeeks);
        const seek = (ms) => new Promise((resolve) => {
          const done = () => { clearTimeout(timer); video.removeEventListener('seeked', done); resolve(); };
          const timer = setTimeout(done, 3000);
          video.addEventListener('seeked', done);
          video.currentTime = ms / 1000;
        });
        for (let at = 0; ; at += step) {
          const ms = Math.min(at, Math.max(0, totalMs - 50));
          await seek(ms);
          sample(ms / 1000);
          onProgress?.(Math.min(1, ms / totalMs));
          if (at >= totalMs - 50) break;
        }
      }
    } finally {
      video.removeAttribute('src');
      video.load();
      if (!blob.remote) URL.revokeObjectURL(url);
    }
  }

  /**
   * How full the bar is `ms` into a wait expected to take `expectedMs`: in step with the time
   * up to four fifths, then ever slower towards full, which it never reaches.
   */
  function writeProgress(ms, expectedMs) {
    const t = Math.max(0, ms) / Math.max(1, expectedMs);
    return t <= 0.8 ? t : 1 - 0.2 * Math.exp(-(t - 0.8) / 0.2);
  }

  /**
   * At most one frame per `everyMs` of the recording: of frames closer together than that, the
   * one that differs more from what came before stays. The last frame always stays, since it
   * is what the screen ended on.
   */
  function spaced(frames, everyMs) {
    const out = [];
    let since = 0; // when the second the last kept frame stands for began
    frames.forEach((f, i) => {
      const prev = out[out.length - 1];
      if (!prev || f.at_ms - since >= everyMs) { out.push(f); since = f.at_ms; }
      else if (i === frames.length - 1 || f.score > prev.score) out[out.length - 1] = f;
    });
    return out;
  }

  /** At most `maxFrames` frames and `maxBytes` in all: those that differ least go first, the first and last never. */
  function thin(frames, maxFrames, maxBytes) {
    const list = [...frames];
    const total = () => list.reduce((n, f) => n + base64Bytes(f.data), 0);
    while (list.length > 2 && (list.length > maxFrames || total() > maxBytes)) {
      let drop = 1;
      for (let i = 2; i < list.length - 1; i++) if (list[i].score < list[drop].score) drop = i;
      list.splice(drop, 1);
    }
    return list.map(({ at_ms, media_type, data }) => ({ at_ms, media_type, data }));
  }

  function base64Of(blob) {
    return new Promise((resolve, reject) => {
      const reader = new FileReader();
      reader.addEventListener('load', () => resolve(String(reader.result).split(',')[1] || ''));
      reader.addEventListener('error', () => reject(reader.error));
      reader.readAsDataURL(blob);
    });
  }

  /** Whether the video itself goes to the server: a model there takes video, and it is small enough and of a type it takes. */
  function sendsVideo(blob) {
    const types = info.recording.video_types || ['video/webm', 'video/mp4'];
    return !blob.remote && !!info.recording.video && types.includes(blob.type) && blob.size <= (info.limits.video_bytes || 16 << 20);
  }

  // -- a new action: record, look, let Cedar write the steps, correct, save --------------------------

  function viewNew(goal) {
    const current = view;
    crumb();
    const body = page.body;
    const stage = el('div', 'cedar-act-stage');
    body.replaceChildren(heading(tr('actions.new.title')), el('p', 'cedar-ag-intro', tr('actions.new.intro')), stage);
    const alive = () => current === view;
    let recording = null; // { blob, durationMs, frames }
    let url = null;

    const fail = (message, retry) => {
      if (!retry) delete stage.dataset.unsaved; // nothing came of it
      const box = el('div', 'cedar-ag-error', message);
      const actions = el('div', 'cedar-ag-form-actions');
      actions.append(button(tr('actions.new.startOver'), () => setup()), ...(retry ? [button(tr('actions.new.tryAgain'), retry, 'primary')] : []));
      stage.replaceChildren(box, actions);
    };

    // 1. What is about to be shown, and what to share. `notice` says why the person is back here.
    function setup(notice) {
      if (url?.startsWith('blob:')) URL.revokeObjectURL(url); url = null;
      recording = null;
      delete stage.dataset.unsaved;
      const what = el('textarea', 'cedar-act-goal');
      what.rows = 2;
      what.maxLength = 1000;
      what.value = goal;
      what.placeholder = tr('actions.new.goalPlaceholder');
      what.addEventListener('input', () => { goal = what.value; });
      const picks = el('div', 'cedar-ag-picks');
      let surface = 'window';
      for (const [id, glyph] of [['window', 'window'], ['monitor', 'screen']]) {
        const pick = el('label', 'cedar-ag-pick');
        const radio = el('input');
        radio.type = 'radio';
        radio.name = 'cedar-act-surface';
        radio.checked = id === surface;
        radio.addEventListener('change', () => { surface = id; });
        pick.append(radio, icon(glyph), el('b', '', tr(`actions.new.surface.${id}`)), el('small', '', tr(`actions.new.surfaceHelp.${id}`)));
        picks.append(pick);
      }
      const file = el('input');
      file.type = 'file';
      file.accept = 'video/*';
      file.hidden = true;
      file.addEventListener('change', () => { if (file.files?.[0]) reduce(file.files[0], 0); });
      let display = null; // which of the app's displays; null is its main one
      const start = button(tr('actions.new.start'), () => record(surface, display), 'primary');
      const upload = button(tr('actions.new.upload'), () => file.click());
      const blocked = !info.supported ? tr('actions.unsupported') : cannotWatch();
      start.disabled = upload.disabled = !!blocked;
      const actions = el('div', 'cedar-ag-form-actions');
      actions.append(link(tr('actions.cancel'), '#/actions', 'copy-btn'), upload, start);
      const form = el('div', 'cedar-ag-form');
      form.append(field(tr('actions.new.goal'), what, tr('actions.new.goalHelp')));
      if (blocked) form.append(el('div', 'cedar-ag-box warn cedar-act-notice', blocked));
      if (typeof notice === 'string') form.append(el('div', 'cedar-ag-box warn cedar-act-notice', notice));
      if (canRecord()) form.append(el('div', 'cedar-ag-legend', tr('actions.new.share')), picks);
      else if (appRecords()) {
        // The app records the whole screen; one window is for a browser to offer.
        surface = 'app';
        const pick = el('label', 'cedar-ag-pick');
        const radio = el('input');
        radio.type = 'radio';
        radio.checked = true;
        pick.append(radio, icon('screen'), el('b', '', tr('actions.new.surface.monitor')), el('small', '', tr('actions.new.surfaceHelp.app')));
        picks.replaceChildren(pick);
        form.append(el('div', 'cedar-ag-legend', tr('actions.new.share')), picks);
        // With several displays, the person picks the one to record.
        appDisplays().then((list) => {
          if (!alive() || !picks.isConnected || list.length < 2) return;
          display = (list.find((d) => d.main) || list[0]).id;
          picks.replaceChildren(...list.map((d) => {
            const one = el('label', 'cedar-ag-pick');
            const choice = el('input');
            choice.type = 'radio';
            choice.name = 'cedar-act-display';
            choice.checked = d.id === display;
            choice.addEventListener('change', () => { display = d.id; });
            const size = tr('actions.new.display.size', { width: String(d.width), height: String(d.height) });
            one.append(choice, icon('screen'), el('b', '', d.name || tr('actions.new.surface.monitor')), el('small', '', d.main ? tr('actions.new.display.main', { size }) : size));
            return one;
          }));
          picks.before(el('div', 'cedar-ag-note', tr('actions.new.display.help')));
        });
      } else { start.hidden = true; upload.className = 'primary'; form.append(el('div', 'cedar-ag-box cedar-act-notice', tr('actions.new.cannotRecord'))); }
      const notes = el('ul', 'cedar-act-notes');
      for (const key of ['small', 'once', 'passwords']) notes.append(el('li', '', tr(`actions.new.note.${key}`)));
      form.append(notes, file, actions);
      stage.replaceChildren(form);
    }

    // 2. Recording.
    async function record(surface, display) {
      stage.dataset.unsaved = ''; // from here on the page has something to lose (summon.js)
      let release;
      const stopped = new Promise((resolve) => { release = resolve; });
      const time = el('span', 'cedar-act-time', '0:00');
      const live = el('div', 'cedar-act-live');
      live.append(el('span', 'cedar-act-dot'), el('b', '', tr('actions.rec.recording')), time);
      const actions = el('div', 'cedar-ag-form-actions');
      // Stopping takes a moment (the recorder finishes its file, the app hands it over): the
      // button says so and can't be pressed twice.
      const stopping = () => {
        stop.disabled = true;
        stop.textContent = tr('actions.rec.stopping');
        live.classList.add('stopping');
      };
      const stop = button(tr('actions.rec.stop'), () => { stopping(); release(); }, 'primary');
      // In the Cedar app the recording can also be stopped from the menu bar: the app says so.
      const fromApp = (e) => { if (e.detail?.state === 'stopping') stopping(); };
      window.addEventListener('cedar-recorder', fromApp);
      actions.append(stop);
      const box = el('div', 'cedar-ag-box');
      box.append(live, el('div', 'cedar-ag-note', tr(surface === 'app' ? 'actions.rec.hintApp' : 'actions.rec.hint')), actions);
      let got;
      try {
        const tick = (elapsed, max) => {
          if (!alive()) return;
          if (!box.isConnected) stage.replaceChildren(box);
          time.textContent = tr('actions.rec.time', { elapsed: clock(elapsed), max: clock(max) });
        };
        got = await (surface === 'app' ? captureInApp(tick, stopped, display) : capture(surface, tick, stopped));
      } catch (e) {
        window.removeEventListener('cedar-recorder', fromApp);
        if (!alive() || e?.cancelled) return;
        // The person closed the browser's dialog without choosing, or the browser (an app's
        // embedded one, say) shares no screen and never asked: back to the start, with a way on.
        if (e?.name === 'NotAllowedError' || e?.name === 'AbortError') { setup(tr('actions.rec.notShared')); return; }
        // macOS keeps the app from the screen until the person allows it.
        if (e?.reason === 'permission') { setup(tr('actions.rec.permission')); return; }
        // It recorded, as far as the app could tell, and no video came of it: say what the
        // system's recorder said, which is what tells why.
        if (e?.reason === 'empty') { setup(`${tr('actions.rec.noFile')}${e.detail ? ` (${e.detail})` : ''}`); return; }
        fail(e?.message || tr('actions.rec.failed'));
        return;
      }
      window.removeEventListener('cedar-recorder', fromApp);
      if (!alive()) return;
      if (!got.blob.size) { fail(tr('actions.rec.empty')); return; }
      reduce(got.blob, got.durationMs);
    }

    // 3. Making it small: the frames in which something changed.
    async function reduce(blob, durationMs) {
      stage.dataset.unsaved = '';
      const bar = el('progress', 'cedar-act-progress');
      bar.max = 1;
      const box = el('div', 'cedar-ag-box');
      box.append(el('b', '', tr('actions.reduce.title')), el('div', 'cedar-ag-note', tr('actions.reduce.note')), bar);
      stage.replaceChildren(box);
      try {
        const options = {
          maxFrames: Math.min(info.limits.frames || 40, 40),
          maxBytes: info.limits.frames_total_bytes || 12 << 20,
          durationMs,
          onProgress: (p) => { bar.value = p; },
        };
        let frames;
        try {
          frames = await keyFrames(blob, options);
        } catch (e) {
          // Playing it from the app's address didn't work in this web view: a recording that
          // isn't huge is taken over whole instead, and read from memory.
          if (!blob.remote || blob.size > 400 << 20) throw e;
          const res = await fetch(blob.remote);
          if (!res.ok) throw new Error(tr('actions.rec.handover'));
          blob = new Blob([await res.arrayBuffer()], { type: blob.type });
          if (!alive()) return;
          frames = await keyFrames(blob, options);
        }
        if (!alive()) return;
        if (!frames.length) { fail(tr('actions.rec.unplayable')); return; }
        recording = { blob, durationMs: durationMs || frames[frames.length - 1].at_ms, frames };
        look();
      } catch (e) {
        if (alive()) fail(e?.message || tr('actions.rec.unplayable'));
      }
    }

    // 4. A look at what was recorded and what of it will be sent.
    function look() {
      const { blob, durationMs, frames } = recording;
      url ||= blob.remote || URL.createObjectURL(blob);
      const video = el('video', 'cedar-act-video');
      video.controls = true;
      video.muted = true;
      video.playsInline = true;
      video.src = url;
      const strip = el('div', 'cedar-act-strip');
      for (const f of frames) {
        const img = el('img');
        img.src = `data:${f.media_type};base64,${f.data}`;
        img.alt = '';
        img.title = clock(f.at_ms);
        img.loading = 'lazy';
        strip.append(img);
      }
      const asVideo = sendsVideo(blob);
      const frameBytes = frames.reduce((n, f) => n + base64Bytes(f.data), 0);
      const facts = el('div', 'cedar-ag-meta');
      facts.append(
        el('span', '', tr('actions.look.length', { length: clock(durationMs) })),
        el('span', '', tr('actions.look.video', { size: megabytes(blob.size) })),
        el('span', '', tr('actions.look.frames', { count: frames.length, size: megabytes(frameBytes) })),
      );
      const sends = el('div', 'cedar-ag-note', asVideo ? tr('actions.look.sendsVideo', { size: megabytes(blob.size) }) : tr('actions.look.sendsFrames', { count: frames.length }));
      const actions = el('div', 'cedar-ag-form-actions');
      actions.append(link(tr('actions.cancel'), '#/actions', 'copy-btn'), button(tr('actions.look.again'), () => setup()), button(tr('actions.look.write'), () => write(asVideo), 'primary'));
      const box = el('div', 'cedar-ag-box');
      box.append(el('b', '', tr('actions.look.title')), video, facts, el('div', 'cedar-act-strip-label', tr('actions.look.kept')), strip, sends);
      stage.replaceChildren(box, actions);
    }

    // 5. Cedar's model writes the steps.
    async function write(asVideo) {
      const { blob, durationMs, frames } = recording;
      const busy = el('div', 'cedar-ag-review');
      busy.append(el('span', 'spinner'), el('span', '', tr('actions.write.busy')));
      // The model answers in one piece, so how far it is can't be known: the bar shows the
      // time gone against the time such a recording usually takes, and slows down towards
      // its end instead of ever standing full before the answer is there.
      const bar = el('progress', 'cedar-act-progress');
      bar.max = 1;
      const gone = el('span', 'cedar-act-elapsed', clock(0));
      const waited = el('div', 'cedar-act-wait');
      waited.append(bar, gone);
      const box = el('div', 'cedar-act-writing');
      box.append(busy, waited);
      stage.replaceChildren(box);
      const expectedMs = asVideo ? 20000 + durationMs / 4 : 8000 + frames.length * 2500;
      const began = Date.now();
      const tick = () => {
        const ms = Date.now() - began;
        bar.value = writeProgress(ms, expectedMs);
        gone.textContent = clock(ms);
      };
      tick();
      const timer = setInterval(() => (box.isConnected ? tick() : clearInterval(timer)), 500);
      try {
        const body = { goal: goal.trim(), duration_ms: Math.round(durationMs), locale: cedarI18n.locale };
        if (asVideo) body.video = { media_type: blob.type, data: await base64Of(blob) };
        else body.frames = frames;
        const result = await deps.api('POST', '/actions/draft', body);
        clearInterval(timer);
        if (!alive()) return;
        const draft = result.draft || {};
        const source = { kind: 'recording', seconds: Math.round(durationMs / 1000), frames: frames.length, watched: result.watched, model: result.model_id };
        // The frames the model picked as worth keeping, by the numbers it was shown them under.
        const pictures = (draft.frames || [])
          .filter((f) => frames[f.frame - 1])
          .map((f) => ({ shows: f.shows || '', media_type: frames[f.frame - 1].media_type, data: frames[f.frame - 1].data }));
        edit({ title: draft.title, summary: draft.summary, site: draft.site, app: draft.app, runs_on: draft.runs_on, steps: draft.steps || [], secrets: draft.secrets || [] }, { source, notes: draft.notes, model: result.model, pictures });
      } catch (e) {
        clearInterval(timer);
        if (alive()) fail(e?.message || tr('actions.write.failed'), () => write(asVideo));
      }
    }

    // 6. The person reads, corrects and saves.
    function edit(action, extra, written) {
      stage.dataset.unsaved = '';
      stage.replaceChildren(form(action, {
        ...extra,
        // Steps that came without a recording have none to go back to.
        cancel: () => (written ? setup() : look()),
        cancelLabel: tr(written ? 'actions.new.startOver' : 'actions.form.backToRecording'),
        save: async (body) => {
          const saved = await deps.api('POST', '/actions', body);
          if (url?.startsWith('blob:')) URL.revokeObjectURL(url); url = null;
          deps.toast(tr('actions.saved'));
          await load();
          location.hash = `#/actions/${saved.id}`;
        },
      }));
    }

    // What this server can do with a recording decides what the first step offers; when that
    // isn't known yet, the step is drawn again once it is, unless the person has moved on.
    const known = started;
    setup();
    const first = stage.firstElementChild;
    if (!known) load().then(() => { if (alive() && stage.firstElementChild === first) setup(); });
    if (handed) {
      const action = handed;
      handed = null;
      edit(action, {}, true);
    }
  }

  // -- the form: an action's text and the passwords stored with it ------------------------------------

  /**
   * The form for `action` ({title, summary, site, steps, secrets}). `save(body)` saves what it
   * holds and may throw; `notes` and `model` say what the model made of a recording.
   */
  function form(action, { save, cancel, cancelLabel, notes, model, source, remove, pictures } = {}) {
    const f = el('form', 'cedar-ag-form');
    const title = input(action.title, { max: 120 });
    title.required = true;
    const summary = input(action.summary, { max: 400 });
    const site = input(action.site, { max: 253, placeholder: 'portal.example.com' });
    const app = input(action.app, { max: 80, placeholder: 'LibreOffice Calc' });
    const runsOn = el('select');
    for (const value of ['browser', 'own_computer', 'computer']) {
      const option = el('option', '', tr(`actions.runsOn.${value}`));
      option.value = value;
      runsOn.append(option);
    }
    // An application is on your own computer unless you say any desktop would do.
    runsOn.value = action.runs_on || (action.app && !action.site ? 'own_computer' : 'browser');
    const where = el('div', 'cedar-ag-box warn');
    const showWhere = () => {
      const why = cannotRun(runsOn.value);
      where.hidden = !why;
      where.textContent = why ? tr(why) : '';
    };
    runsOn.addEventListener('change', showWhere);
    showWhere();
    const steps = el('textarea', 'cedar-act-steps');
    steps.value = (action.steps || []).join('\n');
    steps.rows = Math.min(24, Math.max(6, (action.steps || []).length + 2));
    steps.required = true;
    const error = el('div', 'cedar-ag-error');
    error.hidden = true;

    if (model) f.append(el('div', 'cedar-ag-note', tr('actions.form.written', { model })));
    if (notes) {
      const box = el('div', 'cedar-ag-box warn');
      box.append(el('b', '', tr('actions.form.notes')), el('div', '', notes));
      f.append(box);
    }
    f.append(
      field(tr('actions.form.title'), title),
      field(tr('actions.form.summary'), summary, tr('actions.form.summaryHelp')),
      field(tr('actions.form.steps'), steps, tr('actions.form.stepsHelp')),
      field(tr('actions.form.site'), site, tr('actions.form.siteHelp')),
      field(tr('actions.form.app'), app, tr('actions.form.appHelp')),
      field(tr('actions.form.runsOn'), runsOn, tr('actions.form.runsOnHelp')),
      where,
    );

    // Pictures of the recording kept with the action: what to look for on the screen. `kept`
    // is what is sent; it stays null (leave them as they are) until a saved action's are loaded.
    let kept = pictures ? [...pictures] : null;
    let changed = !!pictures;
    const gallery = el('div', 'cedar-act-pictures');
    const drawPictures = () => {
      gallery.replaceChildren();
      for (const p of kept || []) {
        const fig = el('figure', 'cedar-act-picture');
        const img = el('img');
        img.src = `data:${p.media_type};base64,${p.data}`;
        img.alt = p.shows || '';
        fig.append(img, el('figcaption', '', p.shows || ''), button(tr('actions.form.removePicture'), () => {
          kept.splice(kept.indexOf(p), 1);
          changed = true;
          f.dataset.unsaved = '';
          drawPictures();
        }));
        gallery.append(fig);
      }
      picturesField.hidden = !(kept && kept.length);
    };
    const picturesField = field(tr('actions.form.pictures'), gallery, tr('actions.form.picturesHelp'));
    f.append(picturesField);
    drawPictures();
    if (!pictures && action.id && (action.frames || []).length) {
      deps.api('GET', `/actions/${action.id}/frames`).then((got) => {
        if (changed) return;
        kept = got.frames || [];
        drawPictures();
      }).catch(() => {});
    }

    // Passwords: what the recording showed being typed, and any the person adds.
    const set = el('fieldset', 'cedar-ag-set');
    const rows = el('div', 'cedar-act-secrets');
    const entries = [];
    const freeName = () => {
      const taken = new Set(entries.map((e) => e.name));
      if (!taken.has('password')) return 'password';
      for (let n = 2; ; n++) if (!taken.has(`password_${n}`)) return `password_${n}`;
    };
    const addSecret = (s) => {
      const entry = { name: s.name || freeName(), saved: !!s.saved };
      const label = input(s.label, { max: 80, placeholder: tr('actions.secret.labelPlaceholder') });
      const value = input('', { type: 'password', max: 1024, placeholder: entry.saved ? tr('actions.secret.keep') : tr('actions.secret.value') });
      value.autocomplete = 'new-password';
      value.disabled = !info.secrets;
      entry.label = label;
      entry.value = value;
      const row = el('div', 'cedar-act-secret');
      const head = el('div', 'cedar-act-secret-head');
      head.append(icon('lock'), el('code', '', entry.name), el('span', entry.saved ? 'cedar-ag-chip ok' : 'cedar-ag-chip', tr(entry.saved ? 'actions.secret.stored' : 'actions.secret.notStored')));
      head.append(button(tr('actions.secret.remove'), () => { entries.splice(entries.indexOf(entry), 1); row.remove(); f.dataset.unsaved = ''; }));
      const pair = el('div', 'cedar-ag-row');
      pair.append(field(tr('actions.secret.label'), label), field(tr('actions.secret.password'), value));
      row.append(head, pair);
      rows.append(row);
      entries.push(entry);
    };
    for (const s of action.secrets || []) addSecret(s);
    const add = button(tr('actions.secret.add'), () => addSecret({}));
    set.append(el('div', 'cedar-ag-legend', tr('actions.secret.title')), el('div', 'cedar-ag-note', tr(info.secrets ? 'actions.secret.note' : 'actions.secret.noStorage')), rows, el('div', 'cedar-ag-inline', ''));
    set.lastChild.append(add);
    f.append(set, error);

    const submit = el('button', 'primary', tr('actions.form.save'));
    submit.type = 'submit';
    const actions = el('div', 'cedar-ag-form-actions');
    if (remove) actions.append(button(tr('actions.delete'), remove, 'copy-btn cedar-act-danger'));
    if (cancel) actions.append(button(cancelLabel || tr('actions.cancel'), cancel));
    actions.append(submit);
    f.append(actions);

    f.addEventListener('submit', async (e) => {
      e.preventDefault();
      const body = {
        title: title.value,
        summary: summary.value,
        site: site.value.trim() || null,
        app: app.value.trim() || null,
        runs_on: runsOn.value,
        ...(changed && kept ? { frames: kept } : {}),
        steps: steps.value.split('\n').map((s) => s.replace(/^\s*(?:\d+[.)]|[-*•])\s+/, '').trim()).filter(Boolean),
        secrets: entries.map((s) => ({ name: s.name, label: s.label.value.trim(), ...(s.value.value ? { value: s.value.value } : {}) })),
        ...(source ? { source } : {}),
      };
      error.hidden = true;
      if (!body.site && entries.some((s) => s.value.value)) {
        error.textContent = tr('actions.secret.needsSite');
        error.hidden = false;
        site.focus();
        return;
      }
      submit.disabled = true;
      try {
        await save(body);
      } catch (err) {
        error.textContent = err?.message || tr('actions.saveFailed');
        error.hidden = false;
      } finally {
        submit.disabled = false;
        for (const s of entries) s.value.value = '';
      }
    });
    return f;
  }

  // -- one action --------------------------------------------------------------------------------

  async function viewAction(id) {
    const current = view;
    crumb();
    page.body.replaceChildren(el('p', 'cedar-ag-note', tr('actions.loading')));
    let action;
    try {
      await load();
      action = await deps.api('GET', `/actions/${id}`);
    } catch {
      if (current === view) page.body.replaceChildren(heading(tr('actions.title')), el('div', 'cedar-ag-error', tr('actions.gone')));
      return;
    }
    if (current !== view) return;
    const draw = (a) => {
      const meta = el('div', 'cedar-ag-meta');
      meta.append(el('code', '', a.name), el('span', '', a.uses ? tr('actions.used', { count: a.uses }) : tr('actions.unused')));
      if (a.source?.kind === 'recording') meta.append(el('span', '', tr('actions.fromRecording', { length: clock((a.source.seconds || 0) * 1000) })));
      const edit = form(a, {
        save: async (body) => {
          const saved = await deps.api('PUT', `/actions/${a.id}`, body);
          deps.toast(tr('actions.saved'));
          load();
          if (current === view) draw(saved);
        },
        remove: async () => {
          if (!await cedarConfirm(tr('actions.deleteConfirm', { title: a.title }), { ok: tr('actions.delete') })) return;
          try {
            await deps.api('DELETE', `/actions/${a.id}`);
            await load();
            location.hash = '#/actions';
          } catch (e) { deps.toast(e?.message || tr('actions.saveFailed')); }
        },
      });
      page.body.replaceChildren(heading(a.title), meta, el('p', 'cedar-ag-intro', tr('actions.detail.intro')), edit);
    };
    draw(action);
  }

  // -- wiring ------------------------------------------------------------------------------------

  function bind() {
    // Leaving with Escape, as a dialog would be left, unless one is open on top, a field has the
    // focus, or a recording is being made.
    document.addEventListener('keydown', (e) => {
      if (e.key !== 'Escape' || !page || page.root.hidden || session || document.querySelector('dialog[open]')) return;
      if (/^(INPUT|TEXTAREA|SELECT)$/.test(document.activeElement?.tagName || '')) return;
      leave();
    });
  }

  function init(helpers) {
    deps = helpers;
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', bind);
    else bind();
  }

  /** Load the actions for the sidebar link; once, after the access token is known. */
  async function start() {
    if (started || !deps) return;
    await load();
    started = true;
  }

  /** Open the recorder to show how `goal` is done (the card of something Cedar couldn't do). */
  function show_(goal) {
    location.hash = `#/actions/new${goal ? `?goal=${encodeURIComponent(goal)}` : ''}`;
  }

  /**
   * Review and save `action` ({title, summary, steps, runs_on}) whose steps are already written:
   * the steps Cedar showed the person in a guide (guide.js).
   */
  function fromSteps(action) {
    handed = action;
    if (location.hash === '#/actions/new') route(); else location.hash = '#/actions/new';
  }

  /**
   * "Show Cedar how", for every exchange: each app puts it beside the person's message, next to
   * the run's details. It opens the recorder with that message as what is about to be shown, so
   * the way is there whether or not the model said it couldn't do something (the card of
   * `report_limitation` only appears when the model calls that tool).
   */
  function turnButton(turn) {
    const b = el('button', 'cedar-act-how');
    b.type = 'button';
    b.innerHTML = `<svg viewBox="0 0 24 24" aria-hidden="true">${ICONS.action}</svg>`;
    b.append(el('span', '', tr('actions.showHow')));
    b.title = tr('actions.showHowNote');
    b.addEventListener('click', (e) => {
      e.stopPropagation();
      show_(String(turn?.prompt || '').replace(/\s+/g, ' ').trim().slice(0, 300));
    });
    return b;
  }

  return { init, start, route, record: show_, fromSteps, button: turnButton, keyFrames, thin, spaced };
})();
