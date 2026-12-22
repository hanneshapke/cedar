'use strict';

// Workspace file viewer, shared by every UI. It shows a Markdown file as rendered
// Markdown, a PDF in the browser's own PDF viewer, an image (see image-view.js for the kinds)
// at full size, and a sound file in the browser's own player, in a modal dialog. Each app hands
// over its own helpers through cedarViewer.init(), so this file knows nothing about the app's
// internals:
//
//   fetchFile(path)   -> Promise<Response>  an ok response for a workspace file (sends the access token)
//   renderMarkdown(s) -> html string        the app's Markdown renderer, which escapes all text
//   download(path, button)                  starts a download of the file
//
// The files are fetched with the Authorization header and shown from a blob: URL, because the API
// takes its token from that header only, so a plain <iframe src="/api/..."> would be rejected.
// An image's blob gets the type its extension says, so the browser shows it as that image and
// nothing else; its Markdown's workspace images are drawn by image-view.js when it is loaded.

const cedarViewer = (() => {
  const MAX_MARKDOWN_BYTES = 2 * 1024 * 1024;
  const MAX_IMAGE_BYTES = 16 * 1024 * 1024;
  const MAX_SOUND_BYTES = 200 * 1024 * 1024;
  const SOUNDS = { mp3: 'audio/mpeg', wav: 'audio/wav', ogg: 'audio/ogg', m4a: 'audio/mp4' };
  const KINDS = [[/\.(md|markdown)$/i, 'markdown'], [/\.pdf$/i, 'pdf'], [/\.(mp3|wav|ogg|m4a)$/i, 'sound']];

  let deps = null;
  let ui = null;       // the dialog and its parts, built on first use
  let current = null;  // { path, kind } of the file being shown
  let fileBlob = null; // the PDF or image being shown, for "Open in new tab"
  let fileUrl = null;
  let request = 0;     // bumped on every open and close, so a slow fetch can't draw into a newer view
  // The desktop app's window opens new tabs in the default browser, and only web links there, so
  // a file shown from a blob: URL can't be opened in one.
  const canOpenTab = () => window.__CEDAR_DESKTOP_APP__ !== true;

  /** The image type for `path` when image-view.js is loaded and knows it, else null. */
  const imageType = (path) => (typeof cedarImages === 'undefined' ? null : cedarImages.type(path));

  /** 'markdown', 'pdf', 'sound', 'image', or null when the file can't be previewed. */
  function kind(path) {
    if (typeof path !== 'string') return null;
    return KINDS.find(([re]) => re.test(path))?.[1] ?? (imageType(path) ? 'image' : null);
  }

  function el(tag, className, text) {
    const e = document.createElement(tag);
    if (className) e.className = className;
    if (text !== undefined) e.textContent = text;
    return e;
  }

  function button(label, onClick, icon) {
    const b = el('button', 'copy-btn');
    b.type = 'button';
    if (icon) b.innerHTML = icon;
    b.append(label);
    b.addEventListener('click', onClick);
    return b;
  }

  /** A "View" button ("Play" for sound) for `path`, or null when it isn't a file the viewer can show. */
  function viewButton(path, { label, primary = false, icon } = {}) {
    if (!deps || !kind(path)) return null;
    const sound = kind(path) === 'sound';
    const b = button(label || tr(sound ? 'files.play' : 'files.view'), () => open(path), icon);
    if (primary) b.classList.add('primary');
    b.title = tr(sound ? 'files.playPath' : 'files.viewPath', { path });
    return b;
  }

  function build() {
    const dialog = el('dialog', 'viewer-dialog');
    dialog.setAttribute('aria-labelledby', 'viewer-title');
    const head = el('div', 'viewer-head');
    const title = el('h3', 'viewer-title');
    title.id = 'viewer-title';
    const actions = el('div', 'viewer-actions');
    const openTab = button(tr('files.openTab'), openInNewTab);
    openTab.title = tr('files.openTabHint');
    const download = button(tr('files.download'), (e) => current && deps.download(current.path, e.currentTarget));
    const close = button(tr('files.close'), () => hide());
    actions.append(openTab, download, close);
    head.append(title, actions);
    const body = el('div', 'viewer-body');
    dialog.append(head, body);
    // The browser fires `close` a moment after the dialog closes. If another file was opened in
    // between, that late event must not wipe it.
    dialog.addEventListener('close', () => { if (!dialog.open) reset(); });
    document.body.append(dialog);
    return { dialog, title, body, openTab };
  }

  function setBody(node, mode) {
    ui.body.className = `viewer-body${mode ? ` ${mode}` : ''}`;
    ui.body.replaceChildren(node);
  }

  function setMessage(text) {
    setBody(el('div', 'viewer-message', text));
  }

  /** Forget the open file: drop any pending fetch, free the PDF or image, empty the body. */
  function reset() {
    request++;
    if (fileUrl) URL.revokeObjectURL(fileUrl);
    fileUrl = fileBlob = current = null;
    if (ui) {
      ui.body.className = 'viewer-body';
      ui.body.replaceChildren();
      ui.openTab.hidden = true;
    }
  }

  /** Close the dialog (if open) and forget the file right away. */
  function hide() {
    if (ui?.dialog.open) ui.dialog.close();
    reset();
  }

  const escapeHtml = (s) => s.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

  /** The page "Open in new tab" shows: the file at full size under its own name. An image or a
   *  PDF from a blob: URL would be titled with that URL's random id, and a page can't rename a
   *  tab it didn't write, so the tab gets this page, which shows the file. It runs nothing: its
   *  policy allows the file and its own style only. */
  function tabPage(name, fileUrlForTab, pdf) {
    const title = escapeHtml(name);
    const shown = pdf
      ? `<iframe src="${fileUrlForTab}" title="${title}"></iframe>`
      : `<img src="${fileUrlForTab}" alt="${title}">`;
    return '<!doctype html><html><head><meta charset="utf-8">'
      + '<meta http-equiv="Content-Security-Policy" content="default-src \'none\'; img-src blob:; frame-src blob:; style-src \'unsafe-inline\'">'
      + '<meta name="viewport" content="width=device-width, initial-scale=1">'
      + `<title>${title}</title><style>`
      + 'html,body{margin:0;height:100%;background:#0e0f17;color-scheme:dark}'
      + 'body{display:grid;place-items:center}'
      + 'img{display:block;max-width:100%;max-height:100vh;object-fit:contain;background:#fff}'
      + 'iframe{display:block;width:100vw;height:100vh;border:0}'
      + `</style></head><body>${shown}</body></html>`;
  }

  function openInNewTab() {
    if (!fileBlob || !current) return;
    // Their own URLs, so closing the dialog can't pull the file away from the tab.
    const file = URL.createObjectURL(fileBlob);
    const name = current.path.split('/').pop() || current.path;
    const page = URL.createObjectURL(new Blob([tabPage(name, file, current.kind === 'pdf')], { type: 'text/html' }));
    window.open(page, '_blank', 'noopener');
    setTimeout(() => { URL.revokeObjectURL(page); URL.revokeObjectURL(file); }, 60_000);
  }

  async function showMarkdown(res, id) {
    const tooLarge = () => setMessage(tr('files.tooLarge'));
    if (Number(res.headers.get('Content-Length')) > MAX_MARKDOWN_BYTES) return tooLarge();
    const text = await res.text();
    if (id !== request) return;
    if (text.length > MAX_MARKDOWN_BYTES) return tooLarge();
    if (!text.trim()) return setMessage(tr('files.empty'));
    const page = el('div', 'md');
    page.innerHTML = deps.renderMarkdown(text);
    if (typeof cedarImages !== 'undefined') cedarImages.hydrate(page);
    setBody(page, 'markdown');
  }

  async function showImage(res, id, name, path) {
    const tooLarge = () => setMessage(tr('files.imageTooLarge'));
    if (Number(res.headers.get('Content-Length')) > MAX_IMAGE_BYTES) return tooLarge();
    const bytes = await res.arrayBuffer();
    if (id !== request) return;
    if (bytes.byteLength > MAX_IMAGE_BYTES) return tooLarge();
    // The type comes from the name, never from the server or the bytes, so the browser decodes
    // the file as that image or shows nothing: a .png holding HTML stays inert.
    const type = imageType(path);
    fileBlob = new Blob([bytes], { type });
    fileUrl = URL.createObjectURL(fileBlob);
    const img = el('img', 'viewer-image');
    img.alt = name;
    img.addEventListener('error', () => { if (id === request) setMessage(tr('files.badImage')); });
    img.src = fileUrl;
    setBody(img, 'image');
    // A tab of its own would run an SVG's scripts with this page's origin, so only raster images get one.
    ui.openTab.hidden = !canOpenTab() || type === 'image/svg+xml';
  }

  async function showSound(res, id, name, path) {
    const tooLarge = () => setMessage(tr('files.soundTooLarge'));
    if (Number(res.headers.get('Content-Length')) > MAX_SOUND_BYTES) return tooLarge();
    const bytes = await res.arrayBuffer();
    if (id !== request) return;
    if (bytes.byteLength > MAX_SOUND_BYTES) return tooLarge();
    // As with an image, the type comes from the name: the browser plays it as that or not at all.
    fileUrl = URL.createObjectURL(new Blob([bytes], { type: SOUNDS[path.split('.').pop().toLowerCase()] }));
    const player = el('audio', 'viewer-sound');
    player.controls = true;
    player.setAttribute('aria-label', name);
    player.addEventListener('error', () => { if (id === request) setMessage(tr('files.badSound')); });
    player.src = fileUrl;
    setBody(player, 'sound');
  }

  async function showPdf(res, id, name) {
    const bytes = await res.arrayBuffer();
    if (id !== request) return;
    // A PDF starts with "%PDF-" within its first KiB. Anything else is not shown, whatever its name.
    const start = new TextDecoder('latin1').decode(new Uint8Array(bytes, 0, Math.min(1024, bytes.byteLength)));
    if (!start.includes('%PDF-')) return setMessage(tr('files.badPdf'));
    // The type is forced, so the browser's PDF viewer handles the bytes and never an HTML/SVG
    // document with a .pdf name. The frame must not be sandboxed: Chrome's PDF viewer refuses that.
    fileBlob = new Blob([bytes], { type: 'application/pdf' });
    fileUrl = URL.createObjectURL(fileBlob);
    const frame = el('iframe', 'viewer-pdf');
    frame.title = tr('files.pdfTitle', { name });
    frame.src = fileUrl;
    setBody(frame, 'pdf');
    ui.openTab.hidden = !canOpenTab();
  }

  async function open(path) {
    const k = kind(path);
    if (!deps || !k) return;
    ui ??= build();
    reset();
    const id = request;
    const name = path.split('/').pop();
    current = { path, kind: k };
    ui.title.textContent = name;
    ui.title.title = path;
    setMessage(tr('files.loading'));
    if (!ui.dialog.open) ui.dialog.showModal();
    try {
      const res = await deps.fetchFile(path);
      if (id !== request) return;
      if (k === 'pdf') await showPdf(res, id, name);
      else if (k === 'sound') await showSound(res, id, name, path);
      else if (k === 'image') await showImage(res, id, name, path);
      else await showMarkdown(res, id);
    } catch (e) {
      if (id === request) setMessage(e?.message || tr('files.loadFailed'));
    }
  }

  function init(helpers) {
    deps = helpers;
    window.addEventListener('hashchange', hide); // another conversation is being opened
  }

  return { init, kind, open, close: hide, viewButton };
})();
