'use strict';

// Attaching images, documents and recordings to a message, shared by every UI. PDFs and Word,
// Excel and PowerPoint documents go with any model (cedar saves them in the run's workspace for
// the agent to read); images only while the model the picker has chosen is registered as
// accepting them (see models.js; the app calls setImages as the picker changes, which also shows
// the button); recordings (a voice memo, a meeting) only while the agent can write them down,
// which takes voice input to be turned on (voice.js calls setAudio with what GET /api/voice
// says). Three ways in: a paperclip button by the model picker, dropping files on the message
// box, and pasting them. Files are read in the browser as base64 and go with the message as
// `attachments: [{name, media_type, data}]`; the limits here mirror the server's.
//
// Each app hands over its elements through cedarAttach.init():
//
//   form      the composer form (the drop target)
//   textarea  the message box (paste target)
//   anchor    the model picker; the paperclip goes after it, or after the Tools button that
//             settings.js puts there (its init runs first, so the button exists by then)
//   before    the element the row of chosen files goes before
//   toast(message)   a short notice

const cedarAttach = (() => {
  // The Office documents cedar reads. A browser may not know their type where no Office is installed.
  const OFFICE = {
    docx: 'application/vnd.openxmlformats-officedocument.wordprocessingml.document',
    xlsx: 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',
    pptx: 'application/vnd.openxmlformats-officedocument.presentationml.presentation',
  };
  const PDF = 'application/pdf';
  const IMAGES = ['image/png', 'image/jpeg', 'image/gif', 'image/webp'];
  // What any model takes: documents and tables are saved in the workspace, never shown as images.
  const FILES = [PDF, 'text/csv', 'application/json', ...Object.values(OFFICE)];
  const TYPES = [...IMAGES, ...FILES];
  const FILES_ACCEPT = [...FILES, ...Object.keys(OFFICE).map((e) => `.${e}`)].join(',');
  const ACCEPT = `${IMAGES.join(',')},${FILES_ACCEPT}`;
  const MAX_FILES = 10;
  const MAX_BYTES = 20 * 1024 * 1024;
  const MAX_TOTAL_BYTES = 32 * 1024 * 1024;
  const CLIP = '<svg viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" stroke="none" d="M19.12 15.98Q19.12 18.89 17.03 20.89Q14.94 22.88 12.01 22.88Q9.09 22.88 7.02 20.89Q4.94 18.89 4.94 15.98V6.17Q4.94 4.04 6.47 2.58Q7.99 1.12 10.13 1.12Q12.29 1.12 13.8 2.58Q15.31 4.04 15.31 6.17V15.54Q15.31 16.88 14.34 17.82Q13.37 18.75 12.02 18.75Q10.65 18.75 9.7 17.82Q8.75 16.88 8.75 15.54V6.22H11.5V15.54Q11.5 15.75 11.66 15.88Q11.81 16.01 12.02 16.01Q12.23 16.01 12.4 15.88Q12.56 15.75 12.56 15.54V6.18Q12.56 5.19 11.85 4.52Q11.14 3.85 10.15 3.85Q9.16 3.85 8.43 4.52Q7.69 5.19 7.69 6.17V15.98Q7.69 17.74 8.97 18.94Q10.24 20.15 12.03 20.15Q13.8 20.15 15.08 18.94Q16.35 17.74 16.35 15.98V5.32H19.12Z"/></svg>';

  // Recordings, by the type cedar takes them as; a browser names some of them differently.
  const AUDIO = ['audio/mpeg', 'audio/mp4', 'audio/x-m4a', 'audio/aac', 'audio/wav', 'audio/x-wav', 'audio/ogg', 'audio/webm', 'audio/flac', 'audio/opus'];
  const AUDIO_ALIASES = { 'audio/mp3': 'audio/mpeg', 'audio/m4a': 'audio/mp4', 'audio/wave': 'audio/wav', 'audio/vnd.wave': 'audio/wav', 'audio/x-flac': 'audio/flac', 'audio/x-aac': 'audio/aac' };
  const AUDIO_EXTENSIONS = { mp3: 'audio/mpeg', m4a: 'audio/mp4', aac: 'audio/aac', wav: 'audio/wav', ogg: 'audio/ogg', oga: 'audio/ogg', opus: 'audio/opus', weba: 'audio/webm', flac: 'audio/flac' };
  const AUDIO_ACCEPT = ['audio/*', ...Object.keys(AUDIO_EXTENSIONS).map((e) => `.${e}`)].join(',');

  let deps = null;
  let enabled = false;  // set once the app knows the model
  let images = false;   // the chosen model takes images too
  let audio = false;    // the agent can write recordings down
  let files = [];       // [{name, media_type, size, data, url}]
  let button = null;
  let picker = null;
  let row = null;
  let dragDepth = 0;

  function el(tag, className, text) {
    const e = document.createElement(tag);
    if (className) e.className = className;
    if (text !== undefined) e.textContent = text;
    return e;
  }

  function fmtSize(n) {
    const num = (v, digits) => cedarI18n.number(v, { minimumFractionDigits: digits, maximumFractionDigits: digits, useGrouping: false });
    if (n < 1024) return tr('attach.sizeB', { size: num(n, 0) });
    if (n < 1024 * 1024) return tr('attach.sizeKB', { size: num(n / 1024, n < 10 * 1024 ? 1 : 0) });
    return tr('attach.sizeMB', { size: num(n / (1024 * 1024), 1) });
  }

  function kindOf(file) {
    if (TYPES.includes(file.type)) return file.type;
    if (/\.pdf$/i.test(file.name)) return 'application/pdf';
    if (/\.csv$/i.test(file.name)) return 'text/csv';
    if (/\.json$/i.test(file.name)) return 'application/json';
    const ext = /\.([a-z0-9]+)$/i.exec(file.name)?.[1].toLowerCase();
    if (Object.hasOwn(OFFICE, ext)) return OFFICE[ext];
    // "audio/ogg; codecs=opus" is audio/ogg.
    const type = String(file.type || '').split(';')[0].trim().toLowerCase();
    if (AUDIO.includes(type)) return type;
    if (AUDIO_ALIASES[type]) return AUDIO_ALIASES[type];
    if (AUDIO_EXTENSIONS[ext] && (!type || type.startsWith('audio/') || type === 'video/webm' || type === 'video/ogg')) return AUDIO_EXTENSIONS[ext];
    return null;
  }

  function readBase64(file) {
    return new Promise((resolve, reject) => {
      const reader = new FileReader();
      reader.onerror = () => reject(new Error(tr('attach.readFailed', { name: file.name })));
      // A data URL: "data:<type>;base64,<data>". Only the part after the comma is sent.
      reader.onload = () => resolve(String(reader.result).slice(String(reader.result).indexOf(',') + 1));
      reader.readAsDataURL(file);
    });
  }

  async function add(list) {
    if (!enabled || !list || !list.length) return;
    const total = () => files.reduce((n, f) => n + f.size, 0);
    for (const file of Array.from(list)) {
      const media_type = kindOf(file);
      if (!media_type) { deps.toast(tr('attach.wrongType', { name: file.name })); continue; }
      if (AUDIO.includes(media_type) && !audio) { deps.toast(tr('attach.noAudio', { name: file.name })); continue; }
      if (!FILES.includes(media_type) && !AUDIO.includes(media_type) && !images) { deps.toast(tr('attach.noImages', { name: file.name })); continue; }
      if (!file.size) { deps.toast(tr('attach.empty', { name: file.name })); continue; }
      if (file.size > MAX_BYTES) { deps.toast(tr('attach.tooLarge', { name: file.name, size: fmtSize(MAX_BYTES) })); continue; }
      if (files.length >= MAX_FILES) { deps.toast(tr('attach.tooMany', { count: MAX_FILES })); break; }
      if (total() + file.size > MAX_TOTAL_BYTES) { deps.toast(tr('attach.tooMuch', { size: fmtSize(MAX_TOTAL_BYTES) })); break; }
      let data;
      try {
        data = await readBase64(file);
      } catch (e) {
        deps.toast(e.message);
        continue;
      }
      // An Office document is a ZIP archive ("PK"). One with a password isn't, nor is a .doc under a
      // new name: cedar refuses both, better said now than once the message is written.
      if (Object.values(OFFICE).includes(media_type) && !data.startsWith('UEsDB')) { deps.toast(tr('attach.unreadable', { name: file.name })); continue; }
      if (!enabled || (!FILES.includes(media_type) && !AUDIO.includes(media_type) && !images)) return; // the model changed while reading
      const url = media_type.startsWith('image/') ? URL.createObjectURL(file) : null;
      files.push({ name: file.name, media_type, size: file.size, data, url });
    }
    render();
  }

  function remove(entry) {
    if (entry.url) URL.revokeObjectURL(entry.url);
    files = files.filter((f) => f !== entry);
    render();
  }

  function chip(info, onRemove) {
    const c = el('span', 'cedar-attach-chip');
    c.title = `${info.name} (${fmtSize(info.size)})`;
    if (info.url) {
      const img = el('img', 'cedar-attach-thumb');
      img.src = info.url;
      img.alt = '';
      c.append(img);
    } else {
      const kind = { [PDF]: 'PDF', 'text/csv': 'CSV', 'application/json': 'JSON', [OFFICE.docx]: 'DOCX', [OFFICE.xlsx]: 'XLSX', [OFFICE.pptx]: 'PPTX' }[info.media_type] || (String(info.media_type).startsWith('audio/') ? 'AUDIO' : 'IMG');
      c.append(el('span', 'cedar-attach-kind', kind));
    }
    c.append(el('span', 'cedar-attach-name', info.name), el('span', 'cedar-attach-size', fmtSize(info.size)));
    if (onRemove) {
      const x = el('button', 'cedar-attach-remove', '×');
      x.type = 'button';
      x.setAttribute('aria-label', tr('attach.remove', { name: info.name }));
      x.addEventListener('click', onRemove);
      c.append(x);
    }
    return c;
  }

  /** Static chips for a sent message, from the turn's `attachments` (no bytes, so no thumbnail). */
  function chips(infos) {
    const r = el('span', 'cedar-attach-sent');
    for (const info of infos || []) r.append(chip(info));
    return r;
  }

  function render() {
    if (!row) return;
    row.replaceChildren(...files.map((f) => chip(f, () => remove(f))));
    row.hidden = files.length === 0;
  }

  /** Offer the button; images too if `on`. Chosen images go when the model can't take them. */
  function setImages(on) {
    enabled = true;
    images = Boolean(on);
    syncButton();
    if (!images && files.some((f) => f.media_type.startsWith('image/'))) {
      for (const f of files) if (f.url) URL.revokeObjectURL(f.url);
      files = files.filter((f) => !f.media_type.startsWith('image/'));
      render();
    }
  }

  /** Take recordings too if `on`: the agent can write them down (voice input is turned on). */
  function setAudio(on) {
    audio = Boolean(on);
    syncButton();
  }

  /** Let the chosen files go: all of them, or those of `sent`, the payload of a message that is sent. */
  function clear(sent = files) {
    const gone = files.filter((f) => sent.some((s) => s.data === f.data));
    for (const f of gone) if (f.url) URL.revokeObjectURL(f.url);
    files = files.filter((f) => !gone.includes(f));
    render();
  }

  function syncButton() {
    if (!button) return;
    const what = images ? tr('attach.imagesOrDocuments') : tr('attach.documents');
    button.hidden = !enabled;
    button.title = what;
    button.setAttribute('aria-label', what);
    picker.accept = (images ? ACCEPT : FILES_ACCEPT) + (audio ? `,${AUDIO_ACCEPT}` : '');
  }

  /** What goes with the message: `[{name, media_type, data}]`. */
  function payload() {
    return files.map(({ name, media_type, data }) => ({ name, media_type, data }));
  }

  function hasFiles(e) {
    return Array.from(e.dataTransfer?.types || []).includes('Files');
  }

  function bind() {
    const { form, textarea, anchor, before } = deps;
    picker = el('input');
    picker.type = 'file';
    picker.multiple = true;
    picker.hidden = true;
    picker.addEventListener('change', () => { add(picker.files); picker.value = ''; });

    button = el('button', 'copy-btn cedar-attach-btn');
    button.type = 'button';
    button.innerHTML = CLIP;
    syncButton();
    button.addEventListener('click', () => picker.click());
    const tools = anchor.nextElementSibling;
    (tools?.classList.contains('cedar-set-chip') ? tools : anchor).after(button, picker);

    row = el('div', 'cedar-attach-row');
    row.hidden = true;
    before.before(row);

    form.addEventListener('dragenter', (e) => {
      if (!enabled || !hasFiles(e)) return;
      e.preventDefault();
      dragDepth += 1;
      form.classList.add('cedar-drag');
    });
    form.addEventListener('dragover', (e) => {
      if (!enabled || !hasFiles(e)) return;
      e.preventDefault();
      e.dataTransfer.dropEffect = 'copy';
    });
    form.addEventListener('dragleave', () => {
      if (dragDepth > 0) dragDepth -= 1;
      if (dragDepth === 0) form.classList.remove('cedar-drag');
    });
    form.addEventListener('drop', (e) => {
      if (!enabled || !hasFiles(e)) return;
      e.preventDefault();
      dragDepth = 0;
      form.classList.remove('cedar-drag');
      add(e.dataTransfer.files);
    });
    textarea.addEventListener('paste', (e) => {
      if (!enabled) return;
      const pasted = Array.from(e.clipboardData?.items || []).filter((i) => i.kind === 'file').map((i) => i.getAsFile()).filter(Boolean);
      if (!pasted.length) return;
      e.preventDefault();
      add(pasted);
    });
  }

  function init(helpers) {
    deps = helpers;
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', bind);
    else bind();
  }

  return { init, setImages, setAudio, enabled: () => enabled, count: () => files.length, payload, clear, chips, fmtSize };
})();
