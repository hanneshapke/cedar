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
// While you speak, a waveform in the button follows the microphone (an AudioWorklet hands the
// page its samples, beside the recorder), and the text appears in the
// box as you go. The speech models take whole recordings, not a stream, so what was said so far
// is written down again and again, one request at a time, through the same route: always the
// stretch since the last cut, which is made at a quiet moment once the stretch gets long, and
// what is before the cut is not sent again until the end. When you stop, the whole recording is
// written down once more and that text, which had all of the context, takes the live text's place.
// The live text is a preview: if it fails, the text at the end still comes. Text you edit
// meanwhile is yours: it stays as it is, and only what you say after it is added.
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
//
// A page that sends the box's text awaits cedarVoice.settle() first: sent mid-sentence, the
// message is what was said up to then.

const cedarVoice = (() => {
  const ADMIN_KEY = 'cedar-chat-admin';
  const RATE = 16000;
  /** How often the Settings page asks how far the download is. */
  const POLL_MS = 1000;
  /** The pause between two live requests here, and the least time from one to the next where
   *  the sound goes to another computer: providers count requests (some allow 20 a minute). */
  const LIVE_PAUSE_MS = 500;
  const LIVE_REMOTE_MS = 4000;
  /** Seconds: a stretch longer than this is cut, at the quietest moment that leaves at least
   *  LIVE_KEEP before it and LIVE_TAIL after it. */
  const LIVE_STRETCH = 12;
  const LIVE_KEEP = 6;
  const LIVE_TAIL = 1;
  /** Seconds of a recording's start that the live text may miss before it shows an ellipsis. */
  const LIVE_LATE = 0.3;
  /** A context that has given no sound this long after the microphone opened is made anew. */
  const LIVE_DEAF_MS = 600;
  /** What counts as speech is measured against the microphone's own noise, since microphones
   *  differ in loudness by a factor of thirty and more (a Mac's is quiet without the browser's
   *  automatic gain): so many decibels above it. */
  const SPEECH_DB = 8;
  /** Below this there is no sound at all, only a microphone that is starting or muted. */
  const SILENT_DB = -85;
  /** The waveform: a level every so many milliseconds, so many of them across. */
  const WAVE_MS = 50;
  const WAVE_POINTS = 36;
  /** Hands the microphone's samples to the page, 2048 at a time. */
  const TAP = `registerProcessor('cedar-voice-tap', class extends AudioWorkletProcessor {
    constructor() { super(); this.block = new Float32Array(2048); this.at = 0; }
    process([[channel]]) {
      for (const v of channel || []) {
        this.block[this.at++] = v;
        if (this.at === this.block.length) { this.port.postMessage(this.block); this.at = 0; }
      }
      return true;
    }
  });`;
  const MIC = '<svg viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" stroke="none" d="M8.31 11V5Q8.31 3.46 9.38 2.39Q10.46 1.31 12 1.31Q13.53 1.31 14.61 2.39Q15.69 3.46 15.69 5V11Q15.69 12.54 14.62 13.62Q13.54 14.7 12 14.7Q10.47 14.7 9.39 13.62Q8.31 12.54 8.31 11ZM10.61 22.09V19.05Q7.61 18.65 5.7 16.35Q3.79 14.04 3.79 11H6.53Q6.53 13.28 8.13 14.86Q9.72 16.43 12 16.43Q14.28 16.43 15.87 14.86Q17.47 13.28 17.47 11H20.21Q20.21 14.06 18.28 16.36Q16.35 18.65 13.35 19.05V22.09Z"/></svg>';

  let deps = null;
  let status = null;      // GET /api/voice, as last loaded
  let button = null;
  let label = null;
  let phase = 'idle';     // 'idle' | 'recording' | 'writing'
  let opening = false;    // the microphone was asked for and is not open yet: still 'idle'
  let recorder = null;
  let stream = null;
  let chunks = [];
  let discard = false;
  let startedAt = 0;
  let tick = null;
  let limit = null;
  let ear = null;         // the microphone's sound as it comes in, while recording (see listen)
  let wave = null;        // the waveform's canvas
  let region = null;      // where in the box the dictated text is (see place)
  let live = null;        // what the live text has got to (see follow)
  let done = null;        // resolves once the recording is written down: whether that worked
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
    const ctx = new Ctx();
    let decoded;
    try {
      decoded = await ctx.decodeAudioData(await blob.arrayBuffer());
    } finally {
      ctx.close().catch(() => {});
    }
    return resample(decoded);
  }

  /** An AudioBuffer as 16-bit samples at 16,000 a second on one channel. */
  async function resample(sound) {
    const Offline = window.OfflineAudioContext || window.webkitOfflineAudioContext;
    const frames = Math.max(1, Math.ceil(sound.duration * RATE));
    // One channel out: the context mixes the recording's channels down and resamples it.
    const offline = new Offline(1, frames, RATE);
    const source = offline.createBufferSource();
    source.buffer = sound;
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

  async function writeDown(wav, signal) {
    const headers = { ...(deps.authHeaders ? deps.authHeaders() : {}), 'Content-Type': 'audio/wav' };
    const res = await fetch('/api/voice/transcribe', { method: 'POST', headers, body: wav, signal });
    const data = await res.json().catch(() => null);
    if (!res.ok) throw new Error(data?.error?.message || tr('voice.requestFailed', { status: String(res.status) }));
    return String(data?.text || '');
  }

  // -- the text in the box ------------------------------------------------------------------------

  /** The dictated text goes where the cursor is, in place of what is selected. */
  function place() {
    const box = deps.textarea;
    const at = box.selectionStart ?? box.value.length;
    const selected = box.value.slice(at, box.selectionEnd ?? at);
    // `text` is what the region holds now, `was` what it held before anything was said, and
    // `value` the whole box as it was last seen here.
    region = { at, text: selected, was: selected, value: box.value };
  }

  /** The box changed other than by dictating: finds the region again. An edit of the dictated
   *  text itself makes that text the person's, and only what is said after it is added. */
  function reconcile() {
    const now = deps.textarea.value;
    if (!region || now === region.value) return;
    const old = region.value;
    const most = Math.min(old.length, now.length);
    let head = 0;
    while (head < most && old[head] === now[head]) head += 1;
    let tail = 0;
    while (tail < most - head && old[old.length - 1 - tail] === now[now.length - 1 - tail]) tail += 1;
    const end = region.at + region.text.length;
    const grown = now.length - old.length;
    region.value = now;
    if (head >= end) return;                                          // after it
    if (old.length - tail <= region.at) { region.at += grown; return; }  // before it
    region.at = Math.max(now.length - tail, end + grown);
    region.text = '';
    region.was = '';
    if (live) Object.assign(live, { from: live.shown, start: live.shown, sent: live.shown, settled: '' });
  }

  /** Puts the text into the region, with a space on either side where words would touch. No
   *  text puts back what was there before. */
  function put(text) {
    reconcile();
    const box = deps.textarea;
    const { at, text: old } = region;
    const before = box.value.slice(0, at);
    const after = box.value.slice(at + old.length);
    const lead = text && before && !/\s$/.test(before) ? ' ' : '';
    const trail = text && after && !/^\s/.test(after) ? ' ' : '';
    const next = text ? `${lead}${text}${trail}` : region.was;
    if (next === old) return;
    // The cursor stays at the end of the text, unless the person put it elsewhere.
    const move = (i) => (i < at ? i : i > at + old.length ? i + next.length - old.length : at + next.length - trail.length);
    const from = move(box.selectionStart);
    const to = move(box.selectionEnd);
    box.value = `${before}${next}${after}`;
    region.text = next;
    region.value = box.value;
    box.setSelectionRange(from, to);
    // The page's own listeners grow the box and enable Send.
    box.dispatchEvent(new Event('input', { bubbles: true }));
    if (to === box.value.length) box.scrollTop = box.scrollHeight;
  }

  // -- while you speak ----------------------------------------------------------------------------

  /** A sound context for the microphone, with the tap being loaded into it. */
  function tune(mine) {
    try {
      mine.ctx = new (window.AudioContext || window.webkitAudioContext)();
      mine.rate = mine.ctx.sampleRate;
      mine.ctx.resume().catch(() => {});
      const url = URL.createObjectURL(new Blob([TAP], { type: 'text/javascript' }));
      mine.ready = mine.ctx.audioWorklet.addModule(url).then(() => true, () => false).finally(() => URL.revokeObjectURL(url));
    } catch {
      mine.ctx = null;
      mine.ready = Promise.resolve(false);
    }
  }

  /** Gets ready to hear the microphone, for the waveform and the live text. Called in the click
   *  itself, before the microphone is asked for: the tap is then loaded by the time sound comes,
   *  and the start of what is said is in the live text too. A browser that can't still records:
   *  there is then no live text and no waveform. */
  function hear() {
    hush();
    const mine = { ctx: null, ready: null, blocks: [], length: 0, rate: 0, missed: false, recent: [], coming: [], levels: [], drawn: 0, frame: 0 };
    ear = mine;
    tune(mine);
    return mine;
  }

  /** The microphone is open: draws its waveform and starts the live text. In Safari and the
   *  Mac app a context made before the microphone opened can stay silent, so one that gives
   *  no sound within LIVE_DEAF_MS is made anew, once (`again`). */
  async function listen(mine, from, again) {
    if (ear !== mine) return;
    if (!mine.frame) mine.frame = requestAnimationFrame(drawWave);
    const anew = (why) => {
      if (again || ear !== mine) return;
      console.info(`[voice] no sound from the microphone's context (${why}): making it anew`);
      mine.ctx?.close().catch(() => {});
      tune(mine);
      listen(mine, from, true);
    };
    const { ctx } = mine;
    if (!ctx) { anew('none'); return; }
    try {
      const loaded = await mine.ready;
      if (ear !== mine || mine.ctx !== ctx) return;
      if (!loaded) { anew('no tap'); return; }
      // Opening the microphone can have stopped it.
      ctx.resume().catch(() => {});
      const source = ctx.createMediaStreamSource(from);
      const tap = new AudioWorkletNode(ctx, 'cedar-voice-tap', { channelCount: 1, channelCountMode: 'explicit' });
      let heard = false;
      tap.port.onmessage = (e) => {
        if (ear !== mine || mine.ctx !== ctx) return;
        mine.coming.push(height(mine, decibels(e.data)));
        if (!heard) {
          heard = true;
          // How much was recorded before the first samples came: times below are the
          // recording's. A live text that lacks the start of what was said shows that it does.
          const late = Math.max(0, (Date.now() - startedAt) / 1000 - e.data.length / mine.rate);
          mine.missed = late > LIVE_LATE;
          console.info(`[voice] first sound after ${Math.round(late * 1000)} ms${again ? ', from a context made anew' : ''}`);
          mine.length = Math.round(late * mine.rate);
          mine.blocks.push(new Float32Array(mine.length));
          follow(mine);
        }
        mine.blocks.push(e.data);
        mine.length += e.data.length;
      };
      source.connect(tap);
      // Only what leads to the speakers is run; the tap itself puts out silence.
      tap.connect(ctx.destination);
      setTimeout(() => { if (!heard && mine.ctx === ctx) anew(ctx.state); }, LIVE_DEAF_MS);
    } catch (e) {
      anew(e?.name || 'failed');
    }
  }

  function hush() {
    if (!ear) return;
    cancelAnimationFrame(ear.frame);
    ear.ctx?.close().catch(() => {});
    ear.ctx = null;
    ear = null;
  }

  /** The sound between two times, in seconds. */
  function between(sound, from, to) {
    const first = Math.round(from * sound.rate);
    const out = new Float32Array(Math.max(1, Math.min(sound.length, Math.round(to * sound.rate)) - first));
    let at = 0;
    for (const block of sound.blocks) {
      const skip = Math.max(0, first - at);
      if (skip < block.length && at - first < out.length) {
        const part = block.subarray(skip, first + out.length - at);
        out.set(part, at + skip - first);
      }
      at += block.length;
    }
    return out;
  }

  function rms(samples) {
    let sum = 0;
    for (const v of samples) sum += v * v;
    return Math.sqrt(sum / (samples.length || 1));
  }

  function decibels(samples) {
    return 20 * Math.log10(rms(samples) + 1e-6);
  }

  /** The noise under the sound: a level that a tenth of these stay below. Speech has gaps, so
   *  this is not the speech itself. */
  function noise(levels) {
    const heard = levels.filter((db) => db > SILENT_DB).sort((a, b) => a - b);
    return heard.length ? heard[Math.floor(heard.length / 10)] : SILENT_DB;
  }

  /** How high the waveform is for a level, 0 to 1: between the noise and the loudest of the
   *  last seconds, with the loud end spread out so that syllables show. */
  function height(sound, db) {
    sound.recent.push(db);
    if (sound.recent.length > 100) sound.recent.shift();
    if (db <= SILENT_DB) return 0;
    const low = noise(sound.recent) + 4;
    // Noise alone, which varies by a few decibels, stays low.
    const high = Math.max(low + 20, ...sound.recent);
    return Math.max(0, Math.min(1, (db - low) / (high - low))) ** 1.5;
  }

  /** Whether something was said from `from` on, by the noise of the last ten seconds. */
  function spoken(sound, from, to) {
    const levels = (a) => tenths(between(sound, a, to), sound.rate).map((v) => 20 * Math.log10(v + 1e-6));
    const loudest = Math.max(...levels(from));
    return loudest > SILENT_DB && loudest > noise(levels(Math.max(0, Math.min(from, to - 10)))) + SPEECH_DB;
  }

  /** How loud each tenth of a second is. */
  function tenths(samples, rate) {
    const size = Math.round(rate / 10);
    const out = [];
    for (let i = 0; i < samples.length; i += size) out.push(rms(samples.subarray(i, i + size)));
    return out;
  }

  /** The live text: writes down what was said so far, over and over, until the recording ends. */
  async function follow(sound) {
    // Times in seconds: `from` is where the dictated text begins that is not the person's own
    // yet, `start` where the stretch begins that is still written down anew, `sent` how far the
    // sound was sent, `shown` how far the box shows it. `settled` is the text before `start`.
    const mine = { from: 0, start: 0, sent: 0, shown: 0, settled: '', abort: new AbortController() };
    live = mine;
    const pause = status?.leaves_computer ? LIVE_REMOTE_MS : LIVE_PAUSE_MS;
    let asked = 0;
    // The start of what was said was not heard (see listen): the live text says so.
    const lead = () => (sound.missed && !mine.from ? '… ' : '');
    let settling = false;   // the text up to a cut is there, what follows it is not yet
    for (;;) {
      const since = status?.leaves_computer ? Date.now() - asked : 0;
      await new Promise((resolve) => { setTimeout(resolve, Math.max(100, settling && !status?.leaves_computer ? 0 : pause - since)); });
      if (live !== mine || phase !== 'recording') return;
      reconcile();
      const end = sound.length / sound.rate;
      if (heldBack() || end - mine.sent < 0.5) continue;
      if (!spoken(sound, mine.sent, end)) {
        // Nothing follows the cut: its text is all there is.
        if (settling) { settling = false; mine.shown = mine.sent; put(lead() + mine.settled); }
        continue;
      }
      const { from, start } = mine;
      const stretch = between(sound, start, end);
      let cut = end;
      if (end - start > LIVE_STRETCH) {
        const loud = tenths(stretch, sound.rate);
        const last = loud.length - LIVE_TAIL * 10;
        // After what the box shows, if there is a second to choose from: then the text up to
        // the cut can be shown at once.
        const fresh = Math.ceil((mine.shown - start) * 10);
        let quietest = Math.max(LIVE_KEEP * 10, last - fresh >= 10 ? fresh : 0);
        for (let i = quietest; i < last; i += 1) if (loud[i] < loud[quietest]) quietest = i;
        cut = start + (quietest + 0.5) / 10;
      }
      asked = Date.now();
      let text;
      try {
        const samples = stretch.subarray(0, Math.round((cut - start) * sound.rate));
        const buffer = sound.ctx.createBuffer(1, samples.length, sound.rate);
        buffer.copyToChannel(samples, 0);
        text = await writeDown(toWav(await resample(buffer)), mine.abort.signal);
      } catch {
        return;   // stopped, or refused: the text at the end says what is wrong, if it still is
      }
      if (live !== mine || phase !== 'recording') return;
      reconcile();
      if (mine.from !== from) continue;   // the person took the text over meanwhile
      mine.sent = cut;
      const all = [mine.settled, text].filter(Boolean).join(' ');
      settling = cut < end;
      if (settling) { mine.start = cut; mine.settled = all; }
      // A cut before what is shown waits for the text after it, so that words don't go and come.
      if (cut < mine.shown) continue;
      mine.shown = cut;
      if (all) put(lead() + all);
    }
  }

  /** Draws the last seconds' loudness as one continuous shape that moves to the left. */
  function drawWave(time) {
    if (!ear) return;
    ear.frame = requestAnimationFrame(drawWave);
    const still = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
    // With reduced motion it is redrawn a few times a second and does not glide.
    if (still && time - ear.drawn < 250) return;
    const { levels, coming } = ear;
    // A level comes with each block of sound (about WAVE_MS of it) and they are shown one by
    // one, two when they pile up; with none to show, the shape waits.
    if (time - ear.drawn >= WAVE_MS && coming.length) {
      levels.push(...coming.splice(0, coming.length > 4 ? 2 : 1));
      levels.splice(0, levels.length - WAVE_POINTS - 2);
      ear.drawn = time;
    }
    const scale = window.devicePixelRatio || 1;
    const width = wave.clientWidth;
    const height = wave.clientHeight;
    if (!width) return;
    if (wave.width !== Math.round(width * scale)) { wave.width = Math.round(width * scale); wave.height = Math.round(height * scale); }
    const c = wave.getContext('2d');
    c.setTransform(scale, 0, 0, scale, 0, 0);
    c.clearRect(0, 0, width, height);
    c.fillStyle = getComputedStyle(button).color;
    const step = width / (WAVE_POINTS - 1);
    const glide = still ? 0 : Math.min(1, (time - ear.drawn) / WAVE_MS) * step;
    // Two points more than fit, so that both ends lie outside.
    const points = Array.from({ length: WAVE_POINTS + 2 }, (_, i) => ({
      x: i * step - glide, y: 0.6 + (levels[levels.length - WAVE_POINTS - 2 + i] || 0) * (height / 2 - 0.6),
    }));
    const side = (list, sign) => {
      for (let i = 1; i < list.length; i += 1) {
        const [p, q] = [list[i - 1], list[i]];
        c.quadraticCurveTo(p.x, height / 2 + sign * p.y, (p.x + q.x) / 2, height / 2 + sign * (p.y + q.y) / 2);
      }
    };
    c.beginPath();
    c.moveTo(points[0].x, height / 2 - points[0].y);
    side(points, -1);
    points.reverse();
    c.lineTo(points[0].x, height / 2 + points[0].y);
    side(points, 1);
    c.closePath();
    c.fill();
  }

  // -- start and stop -----------------------------------------------------------------------------

  function release() {
    clearInterval(tick);
    clearTimeout(limit);
    tick = null;
    limit = null;
    live?.abort.abort();
    hush();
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
    // The chat became a private one mid-sentence: what was said is not sent.
    if (phase === 'recording' && heldBack()) cancel();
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
    wave.toggleAttribute('hidden', phase !== 'recording');
  }

  /** The recording ended: its text, written down as a whole, takes the live text's place. */
  async function finish(type, settled) {
    const blob = new Blob(chunks, { type });
    const dropped = discard;
    release();
    let worked = true;
    try {
      if (dropped || !blob.size) { put(''); return; }
      phase = 'writing';
      sync();
      const samples = await toSamples(blob);
      let from;
      let text;
      do {
        // What the person took over is left out, also when they do so only now.
        from = live?.from || 0;
        const rest = samples.subarray(Math.round(from * RATE));
        text = rest.length ? await writeDown(toWav(rest)) : '';
        reconcile();
      } while (from !== (live?.from || 0));
      put(text);
      if (text) deps.textarea.focus();
      else if (!from) deps.toast(tr('voice.nothingHeard'));
    } catch (e) {
      // The live text, if any, stays.
      worked = false;
      deps.toast(tr('voice.failed', { error: e.message }));
    } finally {
      live = null;
      region = null;
      done = null;
      phase = 'idle';
      sync();
      settled(worked);
    }
  }

  /** Before the box is sent: ends a recording and waits for its text. Resolves to whether the
   *  box may be sent, which it may not when the recording could not be written down. */
  async function settle() {
    if (!done) return true;
    stop();
    return done;
  }

  async function start() {
    // Nothing shows until the microphone is open, so people click again. That would open a second
    // one, and only one is let go of when the recording ends.
    if (opening) return;
    // What Cedar is saying would be recorded with the person.
    if (typeof cedarReadAloud !== 'undefined') cedarReadAloud.stop();
    discard = false;
    const heard = hear();
    opening = true;
    try {
      // The plain microphone, without the browser's processing for calls. On a Mac that
      // processing (echo cancellation and what comes with it) takes about a second to start
      // and the recording is silent until it has, which costs a dictated sentence its first
      // words. Nothing is played while recording, so there is no echo to cancel, and the
      // speech models are made for sound as a microphone gives it.
      stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: false, noiseSuppression: false, autoGainControl: false } });
    } catch (e) {
      hush();
      const refused = e?.name === 'NotAllowedError' || e?.name === 'SecurityError';
      deps.toast(refused ? tr(window.__CEDAR_DESKTOP_APP__ ? 'voice.micRefusedApp' : 'voice.micRefused') : tr('voice.noMic'));
      return;
    } finally {
      opening = false;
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
    let settled;
    done = new Promise((resolve) => { settled = resolve; });
    mine.addEventListener('stop', () => finish(mine.mimeType, settled));
    mine.addEventListener('error', () => { discard = true; if (mine.state !== 'inactive') mine.stop(); deps.toast(tr('voice.noMic')); });
    mine.start();
    startedAt = Date.now();
    phase = 'recording';
    live = null;
    place();
    listen(heard, stream);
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
    wave = el('canvas', 'cedar-voice-wave');
    wave.setAttribute('aria-hidden', 'true');
    wave.toggleAttribute('hidden', true);
    button.append(wave, label);
    deps.textarea.addEventListener('input', reconcile);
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

  return { init, refresh, settle, toWav, openPage };
})();
