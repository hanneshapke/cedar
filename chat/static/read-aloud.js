'use strict';

// Read aloud: a button under each finished answer that has Cedar speak it, and the samples of the
// voices in Settings (tts.js). Shown while text to speech is on (Settings → Voice → Text to speech);
// in a private chat only while the text stays on Cedar's computer.
//
// The text goes to POST /api/tts/speak, which answers one piece of it at a time as a WAV file: the
// first is heard after a few seconds however long the answer is, and the next is asked for while
// one plays. The sound goes through one AudioContext opened by the click, since a browser lets a
// page play only what a click started, and the first piece may arrive long after it.

const cedarReadAloud = (() => {
  const SPEAKER = '<svg viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" stroke="none" d="M3 9v6h4l5 5V4L7 9H3zm13.5 3c0-1.77-1.02-3.29-2.5-4.03v8.05c1.48-.73 2.5-2.25 2.5-4.02zM14 3.23v2.06c2.89.86 5 3.54 5 6.71s-2.11 5.85-5 6.71v2.06c4.01-.91 7-4.49 7-8.77s-2.99-7.86-7-8.77z"/></svg>';
  const STOP = '<svg viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" stroke="none" d="M6 6h12v12H6z"/></svg>';
  /** Seconds of silence between two pieces, which end with a sentence. */
  const PAUSE = 0.25;

  let deps = null;
  let playing = null;     // { button, context, abort, watch } while something is read

  const tr = (key, vars) => cedarI18n.t(key, vars);

  function face(button, state) {
    const { icon, text } = {
      idle: { icon: SPEAKER, text: button.cedarLabel },
      waiting: { icon: STOP, text: tr('tts.read.preparing') },
      playing: { icon: STOP, text: tr('tts.read.stop') },
    }[state];
    button.innerHTML = icon;
    button.append(document.createTextNode(text));
    button.dataset.state = state;
  }

  function stop() {
    if (!playing) return;
    const { button, context, abort, watch } = playing;
    playing = null;
    clearInterval(watch);
    abort.abort();
    context.close().catch(() => {});
    face(button, 'idle');
  }

  const sleep = (seconds, signal) => new Promise((resolve) => {
    const timer = setTimeout(resolve, Math.max(0, seconds) * 1000);
    signal.addEventListener('abort', () => { clearTimeout(timer); resolve(); }, { once: true });
  });

  async function fetchPiece(body, signal) {
    const headers = { ...(deps.authHeaders ? deps.authHeaders() : {}), 'Content-Type': 'application/json' };
    const res = await fetch('/api/tts/speak', { method: 'POST', headers, body: JSON.stringify(body), signal });
    if (!res.ok) {
      const data = await res.json().catch(() => null);
      throw new Error(data?.error?.message || tr('pictures.requestFailed', { status: String(res.status) }));
    }
    return { count: Number(res.headers.get('x-speech-pieces')) || 1, bytes: await res.arrayBuffer() };
  }

  /** Reads `request` ({ text, voice?, language? }) aloud; `button` shows how far it is and stops it. */
  async function play(button, request) {
    stop();
    const Context = window.AudioContext || window.webkitAudioContext;
    const context = new Context();
    context.resume().catch(() => {});
    const abort = new AbortController();
    const mine = { button, context, abort };
    // Another conversation was opened, or Settings closed: nobody sees the Stop button any more.
    mine.watch = setInterval(() => { if (playing === mine && !button.getClientRects().length) stop(); }, 500);
    playing = mine;
    face(button, 'waiting');
    try {
      let end = 0;
      for (let piece = 0, count = 1; piece < count; piece += 1) {
        const answer = await fetchPiece({ ...request, piece }, abort.signal);
        const sound = await context.decodeAudioData(answer.bytes);
        if (playing !== mine) return;
        count = answer.count;
        const start = Math.max(context.currentTime + 0.05, end + (piece ? PAUSE : 0));
        const source = context.createBufferSource();
        source.buffer = sound;
        source.connect(context.destination);
        source.start(start);
        end = start + sound.duration;
        face(button, 'playing');
        // The next piece is made while this one plays, and no earlier.
        await sleep(start - context.currentTime, abort.signal);
        if (playing !== mine) return;
      }
      await sleep(end - context.currentTime + 0.2, abort.signal);
    } catch (e) {
      if (playing === mine) deps.toast(tr('tts.read.failed', { error: e.message }));
    }
    if (playing === mine) stop();
  }

  /** A button that reads what `request()` gives, and stops it when pressed again. */
  function button(label, request, className) {
    const b = document.createElement('button');
    b.type = 'button';
    b.className = `cedar-read-btn ${className || ''}`.trim();
    b.cedarLabel = label;
    face(b, 'idle');
    b.addEventListener('click', () => {
      if (playing?.button === b) { stop(); return; }
      const what = request();
      if (what.text) play(b, what);
      else deps.toast(tr('tts.read.nothing'));
    });
    return b;
  }

  /** The words of a rendered answer as they are said: no code, tables, pictures, source numbers or
   *  emoji, a link by its text, and every heading and list item a sentence of its own. */
  function spokenText(root) {
    const copy = root.cloneNode(true);
    for (const e of copy.querySelectorAll('pre, .code-head, table, button, svg, img, figure, audio, script, style, .cedar-image, .cedar-cite, .cedar-read-btn')) e.remove();
    for (const a of copy.querySelectorAll('a')) {
      if (/^https?:\/\//i.test(a.textContent.trim())) {
        try { a.textContent = new URL(a.textContent.trim()).hostname.replace(/^www\./, ''); } catch { /* read as it is */ }
      }
    }
    for (const e of copy.querySelectorAll('br')) e.replaceWith('\n');
    for (const e of copy.querySelectorAll('p, li, ul, ol, h1, h2, h3, h4, h5, h6, blockquote, div')) { e.prepend('\n'); e.append('\n'); }
    return copy.textContent
      .replace(/[\p{Extended_Pictographic}\u200d\ufe0f]/gu, '')
      .split('\n')
      .map((line) => line.replace(/\s+/g, ' ').trim())
      .filter((line) => /[\p{L}\p{N}]/u.test(line))
      .map((line) => (/[.!?…:;,。！？]["'”’»)\]]*$/.test(line) ? line : `${line}.`))
      .join('\n');
  }

  /** Puts the button under a finished answer; whether it shows is the page's (see sync). */
  function attach(note) {
    const text = note?.querySelector('.md');
    if (!text || note.querySelector('.cedar-read-btn') || !spokenText(text)) return;
    note.append(button(tr('tts.read'), () => ({ text: spokenText(text) }), 'cedar-read-answer'));
  }

  /** Shows the buttons while text can be read aloud (`status` is GET /api/tts's answer). */
  function sync(status) {
    const on = Boolean(status) && status.tool !== false
      && (status.mode === 'remote' || (status.mode === 'local' && status.local?.state === 'ready'));
    document.body.classList.toggle('cedar-can-read', on);
    document.body.classList.toggle('cedar-read-leaves', on && status.private_runs === false);
  }

  function init(helpers) {
    deps = helpers;
  }

  return { init, attach, button, sync, stop, spokenText };
})();
